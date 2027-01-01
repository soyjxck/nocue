# Headset EQ and surround for Equalizer APO

Open [index.html](index.html) locally in a current browser. The whole editor is in that file. It needs no server, account or running noCUE service. It creates text files for **Equalizer APO 1.2.1 or later** on Windows. The preview uses your browser’s normal audio output. Applying an export to other programs requires an existing Equalizer APO setup on the headset output. The editor installs nothing and never changes the system configuration.

## Find your sound

1. Start with **Flat** or another preset below. Turn down your volume and disable any existing EQ on the playback device to avoid applying the same adjustments twice.
2. Choose a familiar local audio file and press play. It loops inside this tab. No audio is uploaded, saved in the preset or sent to the noCUE service. Use **Remove** to stop and release the file.
3. Choose **Compare five pairs**. Switch between A and B while the file plays, then select the one you like. **No preference** keeps those two bands unchanged. **Back** repeats a pair. **Cancel** discards the entire comparison.
4. Compare **Original** with **Tuned**. **Use this EQ** copies the tuned result to the sliders. To keep it, download the preset. **Bypass EQ** lets you listen without these filters.

Each round varies two adjacent bands by up to 3 dB in randomized order. The master gain stays fixed across all five comparisons and the review. The ten peaking filters approximate the exported graphic EQ. Crossfeed and multichannel mixing are export-only. This is a preference exercise, independent of SoundID.

## Make a preset

1. Pick **Flat**, **Bass**, **Dialogue**, **Footsteps** or **Cinema**. These are original starting points. Adjust the ten sliders from −12 to +12 dB in 0.5 dB steps. The arrow keys work too.
2. Choose a **Headphone mix** below. Changing the EQ preset leaves the mix and extra gain reduction alone.
3. Name the preset and select **Download .txt**. Keep the file to reopen it with **Open preset**. The editor only accepts its own unmodified exports. It does not save edits between visits.

To start with a ready-made file, use [Dialogue EQ](noCUE-Dialogue.txt), [5.1 to headphones](noCUE-Surround-51.txt) or [7.1 to headphones](noCUE-Surround-71.txt). The two surround examples leave the EQ flat.

## Apply and undo

1. Turn down playback volume before changing filters. Back up your Equalizer APO `config.txt`. The usual folder is `C:\Program Files\EqualizerAPO\config`. Place your exported file beside it.
2. In Equalizer APO’s Configuration Editor, go to the end of the configuration. Add a **Device** selector for the specific headset playback endpoint. Verify the selection before saving. Without this selector the filters can affect other outputs.
3. Add an **Include** immediately below that selector. For the Dialogue example the line is `Include: noCUE-Dialogue.txt`. Use the actual saved name, including any suffix your browser added. Keep this block last because the file selects the post-mix stage and all channels. Save the configuration.
4. To switch presets, change that one Include. **Disable or remove the Include to undo**. Remove the added Device selector if you no longer need it. Keep earlier settings intact. You can also export a bypass file with Flat, zero extra reduction and Keep channel layout.

The editor shows the exact text before download. Each change needs a fresh export and an updated file or Include. You can close the browser after exporting. If the sound stays unchanged, check that the intended output is enabled in Equalizer APO, the filename matches, and playback goes through Windows shared audio. See the [Equalizer APO user guide](https://sourceforge.net/p/equalizerapo/wiki/Documentation/) for troubleshooting.

## Choose the mix

| Headphone mix | Input and output at the post-mix stage | What happens |
| --- | --- | --- |
| Keep channel layout | Any | Apply EQ only. Choose this for Windows spatial sound or another surround processor. |
| Stereo crossfeed | 2 channels | Send a quieter, filtered and delayed copy to the opposite ear. Allow 3 dB for the sum. |
| 5.1 surround to headphones | 6 channels | Fold centre, bass and surrounds into the front pair. Allow 11 dB for the sum. |
| 7.1 surround to headphones | 8 channels | Fold centre, bass, rear and side channels into the front pair. Allow 13 dB for the sum. |

The mix runs only when **both** channel counts match. Other layouts keep the EQ alone. Counts reflect the Windows endpoint at this stage, so even a stereo game can be running through an eight-channel mix. The surround modes assume standard Windows channel order and mute the remaining outputs after mixing. Use them on a multichannel headset endpoint that plays the front pair in your headphones. Avoid applying them to a speaker system.

The surround mixes use different delays and treble cuts for sound reaching the opposite ear from front, rear and side channels. This is a simple directional downmix. It cannot recover surround channels from stereo, create a multichannel endpoint, or provide personalised HRTFs, Dolby or DTS processing. For spatial playback on a stereo headset, Windows also offers [Windows Sonic for Headphones](https://support.microsoft.com/en-us/windows/hardware/drivers/how-to-turn-on-spatial-sound-in-windows). Use one spatial processor at a time.

The EQ preamp subtracts the largest positive band gain plus **Extra gain reduction**. The layout-specific reduction above is separate. This gives the mix headroom, with no peak limiter. Other active filters can still add gain. If you hear distortion, increase the extra reduction and export again.

## Scope and verification

The available references establish PC processing. [OpenLinkHub’s HS80 MAX driver](https://github.com/jurkovic-nikola/OpenLinkHub/blob/4bf0a064de6a4540d3480e85c2b7d1e39951d601/src/devices/hs80maxW/hs80maxW.go#L1143) passes ten bands to its [PipeWire engine](https://github.com/jurkovic-nikola/OpenLinkHub/blob/4bf0a064de6a4540d3480e85c2b7d1e39951d601/src/audio/audio.go). The VOID ELITE Wireless USB capture for receiver `0A55` recorded no commands for EQ or 7.1. The [HeadsetControl capability table](https://github.com/Sapd/HeadsetControl#supported-devices) also lists no Corsair EQ controls. We have no verified headset command for these settings. The exported presets stay on the PC. They do not travel with the headset, map its wheel, or add device controls to the Windows app.

[Sonarworks describes SoundID for Corsair](https://support.sonarworks.com/hc/en-us/articles/20425921164562-SoundID-enabled-Corsair-HS65-SURROUND-and-Corsair-HS65-WIRELESS) as an iCUE feature. We found no public interface for reading or applying those profiles. This editor does not link to SoundID or reproduce its tests.

The files use [Equalizer APO commands](https://sourceforge.net/p/equalizerapo/wiki/Configuration%20reference/) and [virtual channels](https://sourceforge.net/p/equalizerapo/discussion/general/thread/dc6ef44e/). Run `node --test --test-concurrency=1 integrations/audio/test.cjs integrations/audio/listening.test.cjs` from the repository root with Node.js 22 or later. Tests simulate the editor, Web Audio playback controls, comparison choices, file round trips, invalid input, channel routing and gain at zero frequency. No live browser, Equalizer APO installation, headset or listening test was used.
