# Designs for the pump screen

The noCUE app cannot yet select the example designs or open and save design files. This guide describes the screen library.
Design files use `.nocue-design`. The app uses `.nocue` for backups.

A design has a background and up to 12 elements. The library draws it at 480 × 480 pixels, of which a circle can be seen.
The ten examples in `src/design/built_in.rs` use the same format.

```json
{
  "name": "My design",
  "author": "Me",
  "accent": "#3AC8FF", "second": "#FF5C9E", "text": "#FFFFFF",
  "background": { "color": "#141A3C", "second": "#020207", "gradient": "round" },
  "elements": [
    { "kind": "arc", "sensorId": "cooler.coolant", "width": 456, "thickness": 28, "from": 225, "sweep": 270, "glow": 70 },
    { "kind": "number", "sensorId": "cooler.coolant", "y": -20, "height": 130 },
    { "kind": "text", "text": "Hello", "y": 180, "height": 24 }
  ]
}
```

Whatever is left out has its usual value. The types, with a comment on every field, are in `crates/core/src/screen.rs`.

**Places and sizes** are pixels. `x` and `y` go from the middle of the screen to the middle of the element, to the right and down, so everything lies between -240 and 240. A size of 0
is the usual one. `height` is the height of a digit or a capital for anything written, and `width` is then the room there is for it. Elements are drawn in the order of the list.

**Colours.** An element without `colors` takes those of the design: shapes go from `accent` to `second`, and anything written has the colour `text`. With several colours, `coloring`
says what they mean: `along` goes from one end to the other, `reading` picks one by the reading, and `heat` takes the first and turns amber and red when a temperature gets too high.

| `kind` | Shows | Also uses |
|---|---|---|
| `number` | A reading with its name and unit | `text` (its name, `""` for none), `isNameAbove`, `hidesUnit`, `align`, `typeface`, `glow` |
| `text` | `text`, always in capitals | `align`, `typeface`, `glow`; with a `sensorId` its colour can depend on that reading |
| `clock` | `clock`: `time`, `seconds`, `date` or `hands` | as `number`; `width` and `thickness` for `hands` |
| `arc` | How far up its scale a reading is | `width`, `thickness`, `from` and `sweep` (degrees, clockwise from the top), `segments`, `track`, `glow` |
| `bar` | The same in a line, from the bottom if it is higher than wide | `width`, `height`, `segments`, `track`, `glow` |
| `liquid` | The same as a liquid with waves in a round vessel | `width`, `track`, `motion` |
| `graph` | The last `seconds` of a reading, up to 600 | `width`, `height`, `thickness`, `glow` |

**Readings.** `sensorId` is one of `cooler.coolant`, `cooler.probe`, `cooler.pump.rpm`, `cooler.fan1.rpm` and so on, `cpu.temperature`, `cpu.load`, `cpu.clock`, `cpu.power`,
`gpu.temperature`, `gpu.load`, `gpu.clock`, `gpu.power`, `gpu.fan.rpm`, `gpu.hotspot`, `gpu.memory.temperature`, `memory.load`, and `memory.1.temperature` and so on. One that a PC does
not have is shown as a dash. `low` and `high` are the ends of the scale, in Celsius for temperatures, if the usual ones do not suit. An `arc` or a `bar` without a sensor is a decoration
and always full. An `arc` without one can also turn: `motion` 1 is slow and 3 is fast.

**Backgrounds** have one colour or a `gradient` (`down` or `round`), a `pattern` (`lines`, `grid` or `dots`), and a picture if the user has chosen one, made darker by `dim` percent.

## The file

`nocue_screen::pack` and `unpack` write and read the following format for `.nocue-design` files.

| Bytes | Content |
|---|---|
| 13 | `noCUE design` and a line feed |
| 4 | Length of the JSON, little-endian |
| that many | `{"version":1,"design":{...}}` in UTF-8, at most 256 KB |
| the rest | The picture behind the design, if there is one: PNG, JPEG, WebP or GIF, at most 32 MB |

Packing takes out what says something about the user: serial numbers in the ids of sensors, and everything in the picture that is not needed to show it, such as where and when a photo was
taken. A picture that it cannot fully read is refused, because nobody could tell what else is in it. Unpacking looks at all of the picture and cuts every number, text and list down to its
limits, so a file from anywhere can do no more harm than look bad. A file with a higher `version` is refused, because it may need something that this noCUE does not have.
