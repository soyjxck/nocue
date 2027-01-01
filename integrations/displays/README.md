# Display dashboards

## iCUE NEXUS

In **Devices → iCUE NEXUS**, enable **Show dashboard** and set **Starting page** to **Custom**. The display refreshes once a second. Display and touch both start off.

- **Visible tiles** shows the first one to six tiles. Changing the count preserves the settings of hidden tiles.
- **Relative width** takes a value from 1 to 3. With three visible tiles, widths of 1, 2 and 1 give the centre tile half the strip.
- Choose a reading, a clock, the date, a button or a blank tile. **Label** accepts up to 32 printable ASCII characters. An empty label restores the default. Long labels show the next part every three seconds. Each tile has its own accent colour.
- **Show sensor history** adds a chart of up to 60 readings. Combined CPU and GPU tiles chart temperature. For a load chart choose **CPU load** or **GPU load**. Missing readings show dashes and clear the chart. Combined measurements need both inputs.
- **Dashboard brightness** dims the picture from 100% to 0%. At 0% the picture is black and touch is disabled. Raise the brightness in **Devices** to use touch again.

To use touch, turn on **Allow taps, swipes and media controls**. In **Key assignments**, choose the action for each tile number. A label only changes the displayed text. The tile numbers count from the left and share assignments across status pages. Hidden and blank tiles ignore taps. The media page has its own six actions.

## XENEON EDGE

1. Set up the EDGE as an extended Windows display. Under **Devices → XENEON EDGE**, select a **Dashboard layout** other than **Off**.
2. Enable **Dashboard and API** in the app. Review [local connection access](../../docs/INTEGRATIONS.md) before enabling it.
3. On the same PC, open [the local dashboard](http://127.0.0.1:6744/), move it to the EDGE and choose **Follow XENEON EDGE** and **Full screen**.
4. In **Devices**, choose automatic, two, three or six columns, adjust dashboard brightness (10–100%) and contrast (50–150%), or turn the charts off.

These preferences affect the browser's readings grid. Alerts and controls stay at their usual brightness. Narrow windows fall back to automatic columns. Choosing another layout in the browser stops following the EDGE. When several displays have an active layout, the browser follows the first one in the device list.

Both displays use software dimming. noCUE leaves the panel backlight and stored monitor settings alone. It does not import OpenLinkHub display profiles.

## Simulated browser tests

Run `node --test integrations/displays/edge.test.cjs` from the project root. The test supplies the page and readings in memory. It does not open a network connection or use hardware.
