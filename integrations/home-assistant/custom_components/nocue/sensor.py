# SPDX-License-Identifier: GPL-3.0-or-later
"""PC readings, channels and dashboard status."""

from homeassistant.components.sensor import SensorDeviceClass, SensorEntity, SensorStateClass
from homeassistant.const import (
    PERCENTAGE,
    REVOLUTIONS_PER_MINUTE,
    UnitOfElectricCurrent,
    UnitOfElectricPotential,
    UnitOfFrequency,
    UnitOfPower,
    UnitOfTemperature,
)
from homeassistant.core import HomeAssistant
from homeassistant.helpers.entity_platform import AddEntitiesCallback

from .coordinator import NoCueConfigEntry
from .entity import NoCueReading, discover
from .model import Reading

MEASUREMENTS = {
    "temperature": (SensorDeviceClass.TEMPERATURE, UnitOfTemperature.CELSIUS),
    "power": (SensorDeviceClass.POWER, UnitOfPower.WATT),
    "clock": (SensorDeviceClass.FREQUENCY, UnitOfFrequency.MEGAHERTZ),
    "voltage": (SensorDeviceClass.VOLTAGE, UnitOfElectricPotential.VOLT),
    "current": (SensorDeviceClass.CURRENT, UnitOfElectricCurrent.AMPERE),
    "battery": (SensorDeviceClass.BATTERY, PERCENTAGE),
    "speed": (None, REVOLUTIONS_PER_MINUTE),
    "load": (None, PERCENTAGE),
    "percent": (None, PERCENTAGE),
}


async def async_setup_entry(
    hass: HomeAssistant, entry: NoCueConfigEntry, async_add_entities: AddEntitiesCallback
) -> None:
    discover(entry, async_add_entities, lambda: entry.runtime_data.data.sensors, NoCueSensor)


class NoCueSensor(NoCueReading, SensorEntity):
    def __init__(self, entry: NoCueConfigEntry, key: str, reading: Reading) -> None:
        super().__init__(entry, key, reading)
        if measurement := MEASUREMENTS.get(reading.kind):
            self._attr_device_class, self._attr_native_unit_of_measurement = measurement
            self._attr_state_class = SensorStateClass.MEASUREMENT

    @property
    def native_value(self) -> str | float | None:
        return reading.value if (reading := self.reading) else None
