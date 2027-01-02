# noCUE website

Open [index.html](index.html) directly to try the site. It uses relative links, local fonts and a local copy of the device list. No build, account or device access is required.

The site follows the system appearance by default. Choosing Light or Dark saves the preference in this browser when local storage is available. Choosing System clears the override. The gallery keeps the selected view when the theme changes. Use the arrow keys, Home or End to move between views, or open a screenshot at full resolution.

## GitHub Pages

The [noCUE site](https://soyjxck.github.io/nocue/) is served from the root of the `gh-pages` branch. Keep `.nojekyll`, `index.html`, the scripts, stylesheet, license and `assets` directory at this level. The app and release sources live on [main](https://github.com/soyjxck/nocue/tree/main). See [GitHub’s setup guide](https://docs.github.com/en/pages/getting-started-with-github-pages/configuring-a-publishing-source-for-your-github-pages-site).

## Updating a release

- The Windows installer and signature, Linux x86-64 archive, checksums, guides and release notes point to [v0.7.0](https://github.com/soyjxck/nocue/releases/tag/v0.7.0). Check both sets of download links and system requirements when updating the version. The Linux preview offers a simulator and read-only monitoring.
- [devices.js](devices.js) contains a snapshot of the [USB comparison table](https://github.com/soyjxck/nocue/blob/v0.7.0/docs/USB.md). Preserve the restrictions on each entry, including devices with no direct driver. Check the H150i test note and case aliases in [script.js](script.js) against the compatibility guide.
- Refresh the Liquid Glass screenshots from the demo renderer using the `home`, `cooling-own`, `lighting` and `screen` views. Save the dark and light renders as `assets/<view>.png` and `assets/<view>-light.png`, using `cooling` for `cooling-own`. Keep the image dimensions in the HTML in sync. Verify the full-size links as well as the embedded images.

## Credits

The logo and screenshots come from noCUE. The app renders Liquid Glass with the [Hibiki fork of GPUI](https://github.com/soyjxck/gpui/tree/v0.3.0-hibiki.1). The fan is an AI-generated illustration with simulated lighting. The screenshots show simulated readings.

Geist and IBM Plex Mono are served locally from Fontsource’s Latin packages, version 6.0.2. The Open Font License files are in [assets](assets/). The site code follows the project’s [GPL-3.0-or-later license](https://github.com/soyjxck/nocue/blob/v0.7.0/LICENSE).
