// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use nocue_core::state::Alert;

const COOLER: &str = "board-secret";

struct Recovering {
    store: Store,
    loading: AtomicBool,
    damaged: AtomicBool,
}

impl SettingsStore for Recovering {
    fn current(&self) -> Settings {
        let mut now = self.store.current();
        if self.loading.load(SeqCst) {
            now.usable = false;
        }
        if self.damaged.load(SeqCst) {
            now.problem = Some(Alert::new("config-backup", AlertLevel::Warning, "Recovered a backup."));
        }
        now
    }

    fn update(&self, change: &dyn Fn(&mut NoCueConfig)) -> Result<Settings, String> {
        let result = self.store.update(change)?;
        self.damaged.store(false, SeqCst);
        self.loading.store(false, SeqCst);
        Ok(result)
    }

    fn update_if_unchanged(
        &self,
        expected: &[u8],
        prepare: &dyn Fn(&mut NoCueConfig),
        change: &dyn Fn(&mut NoCueConfig),
    ) -> Result<Settings, String> {
        let result = self.store.update_if_unchanged(expected, prepare, change)?;
        self.damaged.store(false, SeqCst);
        self.loading.store(false, SeqCst);
        Ok(result)
    }
}

fn recovering(r: &Rig, loading: bool) -> (Api, Arc<Recovering>) {
    let mut api = api(r, &Arc::default());
    let store = Arc::new(Recovering { store: Store::default(), loading: loading.into(), damaged: (!loading).into() });
    api.settings = store.clone();
    (api, store)
}

#[test]
fn the_first_load_cannot_publish_or_save_temporary_defaults() {
    let mut r = Rig::new();
    let (api, store) = recovering(&r, true);
    api.host.refresh(&*store);
    assert!(api.ready_config().is_none());
    for request in [
        Request::Config,
        Request::SetCooling(CoolingConfig { critical_coolant: 48., ..Default::default() }),
        Request::SetDevice { device_id: COOLER.into(), config: Some(DeviceConfig::default()) },
    ] {
        assert!(matches!(api.handle(request, None).0, Response::Error(message) if message.contains("still reading")));
    }
    assert_eq!(*store.current().config, NoCueConfig::default());
    r.tick();
    r.full();
    assert!(r.state().alerts.iter().any(|a| a.message.contains("still reading") && !a.message.contains("save")));
    store.loading.store(false, SeqCst);
    assert!(api.ready_config().is_some());
    assert!(matches!(api.handle(Request::Config, None).0, Response::Config(_)));
}

#[test]
fn a_backup_cannot_replace_a_refusal_even_on_the_first_edit_or_restore() {
    for restore in [false, true] {
        let mut r = Rig::new();
        let (api, store) = recovering(&r, false);
        let mut trusted = NoCueConfig::default();
        trusted.devices.entry(COOLER.into()).or_default().control = Some(false);
        trusted.devices.entry("other".into()).or_default().control = Some(true);
        r.hub.consent.learn(&trusted, &*r.hub.log);
        store
            .store
            .update(&|old| {
                old.devices.entry(COOLER.into()).or_default().control = Some(true);
                old.devices.entry("never".into()).or_default().control = Some(true);
            })
            .unwrap();
        api.host.refresh(&*store);
        r.tick();
        assert!(!r.trace.has("software"));
        let seen = api.ready_config().unwrap();
        assert!(Arc::ptr_eq(&seen, &api.ready_config().unwrap()));
        assert_eq!(seen.devices[COOLER].control, Some(false));
        assert_eq!(seen.devices["other"].control, Some(true));
        assert_eq!(seen.devices["never"].control, None);
        let result = if restore {
            let expected = nocue_engine::Rules.to_json(&seen).into_bytes();
            api.handle(Request::RestoreIfUnchanged(NoCueConfig::default()), Some(expected))
        } else {
            api.handle(Request::SetGeneral(GeneralConfig { fahrenheit: true }), None)
        };
        assert!(matches!(result.0, Response::Config(_)));
        let saved = store.current().config;
        assert_eq!(saved.devices[COOLER].control, Some(false));
        assert_eq!(saved.devices["other"].control, Some(true));
        r.tick();
        assert!(!r.trace.has("software"));
    }
}

#[test]
fn saving_cooling_after_both_copies_were_damaged_keeps_the_last_answers() {
    let mut r = Rig::new();
    let (api, store) = recovering(&r, true);
    store.damaged.store(true, SeqCst);
    let mut trusted = NoCueConfig::default();
    trusted.devices.entry(COOLER.into()).or_default().control = Some(false);
    trusted.devices.entry("other".into()).or_default().control = Some(true);
    r.hub.consent.learn(&trusted, &*r.hub.log);
    api.host.refresh(&*store);
    assert!(!store.current().usable);
    assert!(matches!(api.handle(Request::SetCooling(CoolingConfig::default()), None).0, Response::Config(_)));
    let saved = store.current();
    assert!(saved.usable && saved.problem.is_none());
    assert_eq!(saved.config.devices[COOLER].control, Some(false));
    assert_eq!(saved.config.devices["other"].control, Some(true));
    r.tick();
    assert!(!r.trace.has("software"));
}
