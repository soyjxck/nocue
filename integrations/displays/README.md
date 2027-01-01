# Display dashboards

Open the [offline display editor](index.html) to design a NEXUS page, import an OpenLinkHub layout, prepare an [ELITE LCD startup picture](index.html#elite) or make a PNG for a keyboard display. It reads only the file you choose. You can use it with the service and dashboard switched off.

## iCUE NEXUS

### Save up to six extra pages

1. In the [editor](index.html#nexus), enter a name and choose the background. Add up to six tiles, move them with the arrows and pick a colour and width for each. **Standard** shows a label and reading. **History** adds a chart to numeric readings. **Large** shows only the value or a text tile. The preview uses example readings and an approximate font.
2. Choose **Copy code**. In **Devices → iCUE NEXUS**, paste the code into one of the six **Page code** fields and save it. A code can contain up to 200 printable ASCII characters, including formatting. The editor warns if you need to shorten a label. Keep codes private if they contain personal labels or device IDs.
3. Pick the page number under **Starting page** and enable **Show dashboard**. Select another starting page to switch without touch. To edit a saved page, copy its code from the app and use **Open code** in the editor. Clear the field in the app to remove that page.
4. Optionally enable **Allow taps, swipes and media controls**. Swipes skip empty slots. Add a **Next page**, **Previous page** or **Go to page** tile for navigation. Links to empty slots do nothing. Saved pages never trigger key assignments, macros or media actions.

The editor offers separate CPU and GPU temperatures, fan speed extremes across channels 1–12, a 12-hour clock and the dashboard readings below. For a specific device, choose a **Sensor ID** widget with the right unit and paste the sensor's `key` from [`nocuectl sensors`](../../docs/CONTROL.md). The opaque `sensor-…` keys work too. A missing or out-of-range reading shows dashes. Check the chosen unit against the sensor kind.

### Import an OpenLinkHub NEXUS profile

Expand **Import a profile or edit a page code**. Choose a JSON file up to 1 MiB. Select a screen, review the warnings and copy one page at a time. Copy your edits before selecting another screen or closing the editor.

- Device profiles with a `screens` map and individual `name` and `tiles` screens preserve the order, relative widths, printable labels, CPU or GPU temperature readings and clocks. The editor marks unsupported characters with question marks.
- For a `profiles` collection such as OpenLinkHub’s `database/nexus/nexus.json`, the editor recreates the CPU, GPU and date/time presets. Numbered buttons become equal-width text tiles with their text colours. The default resource entry is skipped.
- Buttons import as text. Action codes, macros, profile switches, media actions, links, paths, icons, fonts and background files are ignored. Device-specific sensors, battery sources and track information need a replacement widget. The editor lists skipped screens and conversions. Review the result before saving it.

### Use the built-in Custom page

In **Devices → iCUE NEXUS**, enable **Show dashboard** and set **Starting page** to **Custom**. The display refreshes once a second. Display and touch both start off.

- **Visible tiles** shows the first one to six tiles. Changing the count preserves the settings of hidden tiles.
- **Relative width** takes a value from 1 to 3. With three visible tiles, widths of 1, 2 and 1 give the centre tile half the strip.
- Choose a reading, a clock, the date, a button or a blank tile. **Label** accepts up to 32 printable ASCII characters. An empty label restores the default. Long labels show the next part every three seconds. Each tile has its own accent colour.
- **Show sensor history** adds a chart of up to 60 readings. Combined CPU and GPU tiles chart temperature. For a load chart choose **CPU load** or **GPU load**. Missing readings show dashes and clear the chart. Combined measurements need both inputs.
- **Dashboard brightness** dims the picture from 100% to 0%. At 0% the picture is black and touch is disabled. Raise the brightness in **Devices** to use touch again.

To use touch, turn on **Allow taps, swipes and media controls**. In **Key assignments**, choose the action for each tile number. A label only changes the displayed text. The tile numbers count from the left and share assignments across the built-in status pages and **Custom**. Hidden and blank tiles ignore taps. The media page has its own six actions.

## XENEON EDGE

1. Set up the EDGE as an extended Windows display. Under **Devices → XENEON EDGE**, select a **Dashboard layout** other than **Off**.
2. Enable **Dashboard and API** in the app. Review [local connection access](../../docs/INTEGRATIONS.md) before enabling it.
3. On the same PC, open [the local dashboard](http://127.0.0.1:6744/), move it to the EDGE and choose **Follow XENEON EDGE** and **Full screen**.
4. In **Devices**, choose automatic, two, three or six columns, adjust dashboard brightness (10–100%) and contrast (50–150%), or turn the charts off.
5. With **Custom** selected in the app or browser, use the six tile menus for readings, local time or date, connected device count, active scenes, cooling profile, combined CPU and GPU power, hottest processor, lowest battery, slowest fan or channel duty. Give each fan a distinct name to identify its duty. If you rename one, select it again.
6. Open **Controls and readings** to set a neutral, warm, cool or monochrome grid. Each tile has an accent colour and a choice of plain readings, minimum and maximum, average or no chart. Statistics use up to 60 samples. Missing readings clear the samples. The browser remembers the choices if local storage is available.

These preferences affect the browser's readings grid. Alerts and controls stay at their usual brightness. Narrow windows fall back to automatic columns. Choosing another layout in the browser stops following the EDGE. When several displays have an active layout, the browser follows the first one in the device list.

Both displays use software dimming. noCUE leaves the panel backlight and stored monitor settings alone.

## Keyboard displays

In [Keyboard artwork](index.html#keyboard), enter a title, optional subtitle, colours and the pixel dimensions requested by your key or display editor. **Save PNG** downloads a static label. Each side can be 32–1024 pixels. Import it through software that accepts PNG images for your device.

For live readings on a key managed by the Stream Deck app, see [noCUE for Stream Deck](../stream-deck/README.md). The artwork tool does not send images to a keyboard. Direct VANGUARD screen uploads and the GALLEON's separate display interface remain unverified.

## ELITE LCD startup images

Pictures chosen in noCUE’s screen settings play while noCUE controls the display. For a picture that stays on the H150i ELITE LCD XT when no software controls it, the editor prepares a file and **iCUE saves it to the cooler**.

1. Open [ELITE LCD](index.html#elite) and choose a still PNG, JPEG or GIF, or an animated GIF. For animation use a browser with the `ImageDecoder` API such as Edge or Chrome. The file stays in your browser.
2. **Fill circle** crops the picture. **Fit inside circle** leaves room for the corners. Check the first frame, then adjust rotation, zoom, position and the background behind transparent areas.
3. Choose **Prepare GIF**. For an animation, use **Play GIF** to check the converted loop. Choose **Save GIF** to download the 480 × 480 file. For a full-colour still, **Save first frame as PNG** is also available.
4. Keep the original file for the previous startup picture if you may want to restore it. Open iCUE and wait for noCUE to release control. Follow [Corsair’s ELITE LCD instructions](https://www.corsair.com/us/en/explorer/diy-builder/cpu-coolers/how-to-make-a-gif-for-elite-lcd/) to import the GIF under **Hardware Screen** and choose **Save**. Newer iCUE versions group hardware settings under [Device Memory Mode](https://www.corsair.com/us/en/explorer/release-notes/icue/icue-51493/). Quit iCUE from its tray menu when you want noCUE to resume control.

**Limits.** The editor accepts files up to 32 MiB. PNG and JPEG pictures can have up to 26 megapixels. GIFs can be up to 4096 × 4096, with at most 600 frames and 500 million pixels across all frames. The output uses up to 256 colours per frame and loops continuously for animations. The editor caps playback at 25 fps to stay within Corsair’s 30 fps recommendation using whole hundredths of a second. It skips frames as needed and can slow very short loops. If the GIF exceeds 30 MB, lower **Frame rate limit** or reduce **Last frame** and prepare it again.

The editor never opens the device. [OpenLinkHub’s Commander Core driver](https://github.com/jurkovic-nikola/OpenLinkHub/blob/4bf0a064de6a4540d3480e85c2b7d1e39951d601/src/devices/cc/cc.go#L3785-L3861) shows how to stream pictures. We have no verified way to read back a stored picture or restore it after an interrupted write. noCUE leaves startup storage alone. Conversion has been tested offline. Import and playback on the cooler remain unverified.

## Simulated browser tests

Run `node --test --test-concurrency=1 integrations/displays/edge.test.cjs integrations/displays/editor.test.cjs integrations/displays/elite.test.cjs` from the project root. Tests supply files, controls and readings in memory. They do not open a browser, a network connection or a hardware device.
