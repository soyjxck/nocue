// SPDX-License-Identifier: GPL-3.0-or-later
//! Local WMI only. All namespaces, classes and properties are fixed by the reader.
use crate::sensors::fans::{Fields, Header, LenovoFan, MAX_ROWS, Provider};
use std::time::{Duration, Instant};
use windows::{
    Win32::System::{
        Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CoUninitialize, EOAC_NONE,
            RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
        },
        Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE},
        Variant::{VARIANT, VT_BSTR, VT_I2, VT_I4, VT_R4, VT_R8, VT_UI1, VT_UI2, VT_UI4},
        Wmi::{
            IWbemClassObject, IWbemLocator, IWbemServices, WBEM_FLAG_CONNECT_USE_MAX_WAIT, WBEM_FLAG_FORWARD_ONLY,
            WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_S_FALSE, WBEM_S_NO_ERROR, WbemLocator,
        },
    },
    core::{BSTR, HSTRING, w},
};

fn query(provider: Provider) -> (&'static str, &'static str) {
    const MONITOR: &str = "SELECT Name,Identifier,Parent,SensorType,Value FROM Sensor WHERE SensorType='Fan'";
    match provider {
        Provider::Hp => (
            r"ROOT\HP\InstrumentedBIOS",
            "SELECT Name,SensorType,BaseUnits,OperationalStatus,CurrentState,CurrentReading,UnitModifier \
             FROM HP_BIOSNumericSensor WHERE SensorType=5",
        ),
        Provider::Dell => (
            r"ROOT\dcim\sysman",
            "SELECT DeviceID,ElementName,SensorType,BaseUnits,RateUnits,CurrentState,CurrentReading,UnitModifier \
             FROM DCIM_NumericSensor WHERE SensorType=5",
        ),
        Provider::Lenovo => {
            (r"ROOT\WMI", "SELECT IDs,Capability FROM LENOVO_CAPABILITY_DATA_00 WHERE Active=TRUE AND (IDs=67305473 OR IDs=67305474)")
        }
        Provider::Libre => (r"ROOT\LibreHardwareMonitor", MONITOR),
        Provider::Open => (r"ROOT\OpenHardwareMonitor", MONITOR),
    }
}

fn property(row: &IWbemClassObject, name: &str) -> Option<VARIANT> {
    let mut result = VARIANT::default();
    // SAFETY: The UTF-16 property name is terminated, the output is empty and both live through Get.
    unsafe { row.Get(&HSTRING::from(name), 0, &mut result, None, None) }.ok()?;
    Some(result)
}

struct Row<F>(F);

impl<F: Fn(&str) -> Option<VARIANT>> Fields for Row<F> {
    fn text(&self, name: &str) -> Option<String> {
        let value = self.0(name)?;
        if value.vt() != VT_BSTR {
            return None;
        }
        // SAFETY: Only a direct VT_BSTR reaches this branch. Borrow its contents before the variant is dropped.
        let data = unsafe { &value.Anonymous.Anonymous.Anonymous.bstrVal };
        if data.len() > 128 {
            return None;
        }
        String::from_utf16(data).ok()
    }

    fn integer(&self, name: &str) -> Option<i32> {
        let value = self.0(name)?;
        match value.vt() {
            VT_UI1 | VT_UI2 | VT_I2 | VT_UI4 | VT_I4 => i32::try_from(&value).ok(),
            _ => None,
        }
    }

    fn real(&self, name: &str) -> Option<f64> {
        let value = self.0(name)?;
        match value.vt() {
            VT_R4 | VT_R8 => f64::try_from(&value).ok(),
            _ => None,
        }
    }
}

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: This local guard balances one successful CoInitializeEx after all COM interfaces have dropped.
        unsafe { CoUninitialize() };
    }
}

pub(in crate::sensors) fn fan_headers(provider: Provider) -> Option<Vec<Header>> {
    let (namespace, statement) = query(provider);
    // SAFETY: COM is initialized and torn down on this worker only. No process-wide security settings are changed.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok().ok()?;
    let _apartment = Apartment;
    // SAFETY: The in-process WMI locator implements IWbemLocator, no aggregation.
    let locator: IWbemLocator = unsafe { CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER) }.ok()?;
    let empty = BSTR::new();
    // SAFETY: All strings live through the call. Use the local machine, current credentials and a bounded connection wait.
    let service =
        unsafe { locator.ConnectServer(&BSTR::from(namespace), &empty, &empty, &empty, WBEM_FLAG_CONNECT_USE_MAX_WAIT.0, &empty, None) }
            .ok()?;
    // SAFETY: This is the live local IWbemServices proxy. No principal name or explicit credentials are supplied.
    unsafe {
        CoSetProxyBlanket(
            &service,
            RPC_C_AUTHN_WINNT,
            RPC_C_AUTHZ_NONE,
            None,
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )
    }
    .ok()?;
    let rows = select(&service, statement)?;
    if provider == Provider::Lenovo {
        return lenovo(&service, &rows);
    }
    Some(rows.iter().filter_map(|row| provider.header(&Row(|name: &str| property(row, name)))).collect())
}

fn select(service: &IWbemServices, statement: &'static str) -> Option<Vec<IWbemClassObject>> {
    let flags = WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY;
    // SAFETY: The query and language are fixed, valid BSTRs. No callbacks or caller-owned context are retained.
    let rows = unsafe { service.ExecQuery(&BSTR::from("WQL"), &BSTR::from(statement), flags, None) }.ok()?;
    collect_rows(|timeout| {
        let mut object = [None];
        let mut count = 0;
        // SAFETY: One empty interface slot and a writable count remain live until Next returns.
        let status = unsafe { rows.Next(timeout, &mut object, &mut count) };
        let [item] = object;
        (status.0, count, item)
    })
}

fn collect_rows<T>(mut next: impl FnMut(i32) -> (i32, u32, Option<T>)) -> Option<Vec<T>> {
    let start = Instant::now();
    let mut rows = Vec::new();
    for _ in 0..=MAX_ROWS {
        let remaining = Duration::from_secs(1).checked_sub(start.elapsed())?;
        match next(remaining.as_millis() as i32) {
            (code, 0, None) if code == WBEM_S_FALSE.0 => return Some(rows),
            (code, 1, Some(row)) if code == WBEM_S_NO_ERROR.0 => rows.push(row),
            // A timeout, partial enumeration or invalid count cannot establish unique header identities.
            _ => return None,
        }
    }
    None
}

fn instance_path(name: &str) -> Option<String> {
    // Build only the local class's relative path. Never accept a WMI path, class or method from a property.
    if name.is_empty() || name.len() > 128 || !name.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'\\' | b'_' | b'-' | b'&')) {
        return None;
    }
    Some(format!(r#"LENOVO_OTHER_METHOD.InstanceName="{}""#, name.replace('\\', r"\\")))
}

fn lenovo(service: &IWbemServices, rows: &[IWbemClassObject]) -> Option<Vec<Header>> {
    let capabilities = rows
        .iter()
        .map(|row| {
            let fields = Row(|name: &str| property(row, name));
            Some((fields.integer("IDs")?, fields.integer("Capability")?))
        })
        .collect::<Option<Vec<_>>>()?;
    let mut fans = LenovoFan::readable(&capabilities).peekable();
    fans.peek()?;
    let instances = select(service, "SELECT InstanceName FROM LENOVO_OTHER_METHOD WHERE Active=TRUE")?;
    let [instance] = instances.as_slice() else { return None };
    let name = Row(|name: &str| property(instance, name)).text("InstanceName")?;
    let path = BSTR::from(instance_path(&name)?.as_str());
    let mut class = None;
    let mut signature = None;
    let mut output = None;
    // SAFETY: Query a fixed local class definition and its read-only method's schema into empty interface slots.
    unsafe {
        service.GetObject(&BSTR::from("LENOVO_OTHER_METHOD"), Default::default(), None, Some(&mut class), None).ok()?;
        class?.GetMethod(w!("GetFeatureValue"), 0, &mut signature, &mut output).ok()?;
    }
    let input = signature?;
    Some(fans.filter_map(|fan| fan.header(lenovo_rpm(service, &path, &input, fan)?)).collect())
}

fn lenovo_rpm(service: &IWbemServices, path: &BSTR, signature: &IWbemClassObject, fan: LenovoFan) -> Option<i32> {
    let mut result = None;
    // SAFETY: Put populates only the local, newly allocated input object. WMI represents a CIM_UINT32 as VT_I4.
    // All input references live through ExecMethod. The result slot is empty and used only on success.
    let response = unsafe {
        let input = signature.SpawnInstance(0).ok()?;
        input.Put(w!("IDs"), 0, &VARIANT::from(fan as i32), 0).ok()?;
        service
            .ExecMethod(path, &BSTR::from("GetFeatureValue"), WBEM_FLAG_RETURN_IMMEDIATELY, None, &input, None, Some(&mut result))
            .ok()?;
        result?.GetResultObject(500).ok()?
    };
    Row(|name: &str| property(&response, name)).integer("value")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_timed_out_invalid_and_oversized_enumerations_are_discarded() {
        let one = (WBEM_S_NO_ERROR.0, 1, Some(1));
        let end = (WBEM_S_FALSE.0, 0, None);
        for bad in
            [(windows::Win32::System::Wmi::WBEM_S_TIMEDOUT.0, 0, None), (-1, 0, None), (0, 1, None), (0, 2, Some(1)), (1, 0, Some(1))]
        {
            let mut replies = [one, bad, end].into_iter();
            assert!(collect_rows(|_| replies.next().unwrap()).is_none());
        }
        assert!(collect_rows(|_| one).is_none());
        let mut replies = std::iter::repeat_n(one, MAX_ROWS);
        assert_eq!(collect_rows(|_| replies.next().unwrap_or(end)).unwrap().len(), MAX_ROWS);
    }

    #[test]
    fn only_a_quoted_local_lenovo_instance_can_be_addressed() {
        assert_eq!(instance_path(r"ACPI\PNP0C14\0_0").as_deref(), Some(r#"LENOVO_OTHER_METHOD.InstanceName="ACPI\\PNP0C14\\0_0""#));
        for name in ["", "x.y", "a\0b", "x\"", r"\\other\root\WMI:Other", "Other=1", &"x".repeat(129)] {
            assert!(instance_path(name).is_none());
        }
        let (_, statement) = query(Provider::Lenovo);
        for fan in [LenovoFan::One, LenovoFan::Two] {
            assert!(statement.contains(&(fan as i32).to_string()));
        }
    }

    #[test]
    fn properties_accept_only_the_expected_variant_types_without_coercing_empty_values() {
        let fields = Row(|name: &str| {
            Some(match name {
                "Name" => VARIANT::from("CPU Fan"),
                "CurrentReading" => VARIANT::from(1770i32),
                "SensorType" => VARIANT::from(5u16),
                "UnitModifier" => VARIANT::from(-1i32),
                "Value" => VARIANT::from(920.5f32),
                "TooLong" => VARIANT::from("a".repeat(129).as_str()),
                "String" => VARIANT::from("840"),
                "Empty" => VARIANT::default(),
                "Bad" => VARIANT::from(u32::MAX),
                _ => return None,
            })
        });
        assert_eq!(fields.text("Name").as_deref(), Some("CPU Fan"));
        assert_eq!(fields.integer("CurrentReading"), Some(1770));
        assert_eq!(fields.integer("SensorType"), Some(5));
        assert_eq!(fields.integer("UnitModifier"), Some(-1));
        assert_eq!(fields.real("Value"), Some(920.5));
        assert_eq!(fields.text("TooLong"), None);
        assert_eq!(fields.text("CurrentReading"), None);
        assert_eq!(fields.integer("Bad"), None);
        for name in ["Empty", "Missing", "String"] {
            assert_eq!(fields.integer(name), None);
            assert_eq!(fields.real(name), None);
        }
    }
}
