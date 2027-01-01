# Headset EQ and headphone mixes

Open [index.html](index.html) locally in a current browser. The whole editor is in that file. It needs no server, account or running noCUE service. It installs nothing and leaves your system configuration alone.

| Goal | What to use |
| --- | --- |
| Compare settings with a local track | **Choose audio** in the browser |
| Reuse your adjustments with other presets | **Listening profile** and a local .profile.json file |
| Make an equalized WAV copy | **Keep channel layout**, the .txt preset and the standalone noCUE filter |
| Filter stereo samples from a playback host | **Keep channel layout**, the .txt preset and `nocue-eq --stream` |
| Apply EQ to a single Windows output across apps | **noCUE Audio → Apply EQ to one output** with Equalizer APO already enabled |
| Temporarily use a playback device’s own equalizer | **noCUE Audio → Inspect this device’s driver EQ**, then **Try a temporary driver EQ** if supported |
| Listen to Windows apps through a second output | **noCUE Audio** with a stereo .txt preset or CamillaDSP with a .yml export |
| Apply EQ or a headphone mix to one endpoint | The .txt preset and **Equalizer APO 1.2.1 or later** |
| Test the native Windows effect without playing sound | [Development DLL and synthetic host](#native-windows-apo-prototype) |

## Single-output EQ on Windows

In the installed 0.4.0 preview, go to **Settings → Audio and onboard profiles**. **Edit EQ** opens the browser editor. Use **Keep channel layout** and download a .txt preset. **Open noCUE Audio** opens the playback menu. You can also launch **noCUE Audio** from Start or run the commands below from the installation directory. Both single-output options offer the built-in Dialogue preset if you leave the path blank.

Pick one method and turn down the volume before switching. Other filters can compound the result.

### Apply a preset with Equalizer APO

1. Enable [Equalizer APO](https://sourceforge.net/p/equalizerapo/wiki/Documentation/) for the intended playback device first. Close other EQ editors. The helper uses the standard `%ProgramFiles%\EqualizerAPO\config\config.txt` installation and requires a writable UTF-8 configuration. For a different location, use the manual steps below.
2. Choose **Apply EQ to one output**. Enter the preset path or press Enter for Dialogue. Choose the playback device. Check the output name and the configuration path before typing `APPLY`.
3. Listen at low volume. The [Device and Stage commands](https://sourceforge.net/p/equalizerapo/wiki/Configuration%20reference/) select the playback GUID and post-mix stage. The change persists across restarts and can affect everyone using that output. Existing filters remain active. Applications using exclusive or direct audio paths may bypass system effects.
4. To switch, apply another preset. Each change replaces just the final noCUE section and keeps a dated recovery copy beside the file. To remove the section, choose **Remove noCUE filters** and type `REMOVE`. If the section moved or was edited, review the file and recovery copy manually. Other programs can also edit this file, so avoid concurrent changes.

```powershell
.\nocue-audio.exe --system-status
.\nocue-audio.exe --system
.\nocue-audio.exe --system-off
```

The helper checks the resulting file and backup. A checksum detects accidental changes to the noCUE section. Finish any other noCUE Audio operation in this Windows session before editing. The helper cannot confirm that the audio engine loaded Equalizer APO. If the sound stays unchanged, check the playback endpoint and the APO’s device selection. noCUE never installs a driver.

### Try the playback driver’s equalizer

```powershell
.\nocue-audio.exe --driver-status
.\nocue-audio.exe --driver
```

Choose the headset each time. Status reads the [driver’s frequency bands](https://learn.microsoft.com/en-us/windows-hardware/drivers/audio/ksproperty-audio-eq-bands) and reported levels. Many playback drivers expose no usable equalizer. Changes require a single unambiguous path, matching stereo settings without boost, known ranges and verified readback.

When the EQ is adjustable, status shows the range and step size both channels can use. Windows allows [independent channels to have different limits and steps](https://learn.microsoft.com/en-us/windows-hardware/drivers/audio/exposing-multichannel-nodes). If one uses 0.5 dB steps and the other 0.75 dB, noCUE uses 1.5 dB steps on both. Linked channels must report identical ranges. noCUE interpolates the ten preset gains onto the reported band centres, applies headroom and rounds toward the next shared cut. If a cut exceeds either channel’s limits, reduce it in the editor and export again.

Review the current and proposed settings. Type `APPLY` to try them and **press Enter to restore the previous settings**. Keep this window open and leave the device connected. The helper rereads both channels before changes and checks [actual levels](https://learn.microsoft.com/en-us/windows-hardware/drivers/audio/ksproperty-audio-eq-level) after each write. It skips restoring an altered channel if doing so could overwrite another change. A simultaneous change, driver failure, forced exit or disconnect can leave settings in effect. Check the driver’s controls if restoration is uncertain. This path has only been tested with simulated drivers.

## Listen through a second Windows output

Version 0.4.0 includes **noCUE Audio**. It uses [WASAPI loopback](https://learn.microsoft.com/en-us/windows/win32/coreaudio/loopback-recording) to process the shared playback mix on one Windows output and send a stereo copy to another. This includes notifications and calls routed to the source. It never opens a microphone, saves audio, or changes your default output.

1. Choose a spare playback output for Windows apps, such as a monitor with its speakers switched off. Leave the playback device enabled. The original output keeps playing. Check that no other software routes the headset back to this output.
2. Turn down the headset volume. Open **noCUE Audio** from Start, then choose **Play a filtered copy on a second output**, or run `nocue-audio.exe --route "C:\Music\My preset.txt"`. Use `nocue-audio.exe --list` to list active playback devices without starting a stream.
3. Select the source number, then the headset number. Check both names and type `PLAY`. Press Enter to stop. If a device disconnects, reconnect it and choose both outputs again.

The helper requests shared 48 kHz stereo and buffers audio to compensate for different device clocks. This adds latency. Only one route can run in a Windows session. Apps using another output, protected streams and exclusive playback can bypass this mix. For in-place processing on a single output, use the Equalizer APO instructions below.

## Find your sound

1. Start with **Flat** or another preset below. Turn down your volume and disable any existing EQ on the playback device to avoid applying the same adjustments twice.
2. Choose a familiar local audio file and press play. It loops inside this tab. No audio is uploaded, saved in the preset or sent to the noCUE service. Use **Remove** to stop and release the file.
3. Choose **Compare five pairs** for broad adjustments or **Refine ten bands** for individual frequencies. Switch between A and B while the file plays, then select the one you like. **No preference** keeps the current gains. **Back** repeats a pair. **Cancel** discards the entire comparison.
4. Compare **Original** with **Tuned**. **Use this EQ** copies the tuned result to the sliders. To keep it, download the preset. **Bypass EQ** lets you listen without these filters.

The five-pair test varies two adjacent bands by up to 3 dB. The ten-pair test varies one band by up to 1.5 dB. Try the second after accepting a first pass. The order within each pair is randomized. The master gain stays fixed through each test and its review. These comparisons are independent of SoundID.

## Keep a listening profile

1. Choose a starting EQ. Accept your first comparison with **Use this EQ** to create a profile automatically. To tune without playing a track, choose **Start profile** and adjust the sliders.
2. With the profile on, sliders and accepted comparisons update your preferences. The preset buttons change the starting EQ underneath them. For example, a +2 dB preference at 32 Hz gives +2 dB on Flat and +6 dB on Bass. Gains stop at ±12 dB. The editor lists bands that reached that limit and keeps the original adjustment for other presets.
3. Choose **Use base EQ** to hear the starting point. **Apply profile** adds your adjustments back once. While the profile is off, editing and comparing change only the base EQ.
4. Name the profile and select **Download profile**. The .profile.json file contains a format version, a name and ten adjustments in dB. The audio, output names, mix, trim and starting EQ stay out of the file. Save before replacing the profile or closing the tab.
5. On another visit, use **Open profile**, pick your starting EQ and select **Apply profile**. Opening a profile leaves it off. **Clear profile** forgets the adjustments and leaves the current slider positions in place.

For playback, use **Download .txt** with the profile on. Both .txt and CamillaDSP exports include the final gains. Opening a .txt switches the profile off so the editor doesn’t apply it twice. Profiles record your preferences and do not measure hearing thresholds.

## Make a preset

1. Pick **Flat**, **Bass**, **Dialogue**, **Footsteps** or **Cinema**. These are original starting points. Adjust the ten sliders from −12 to +12 dB in 0.5 dB steps. The arrow keys work too.
2. Choose a **Headphone mix** below. Changing the EQ preset leaves the mix and extra gain reduction alone.
3. Name the preset and select **Download .txt**. Keep the file to reopen it with **Open preset**. The editor only accepts its own unmodified exports. It does not save edits between visits.

To start with a ready-made file, use [Dialogue EQ](noCUE-Dialogue.txt), [5.1 to headphones](noCUE-Surround-51.txt) or [7.1 to headphones](noCUE-Surround-71.txt). The two surround examples leave the EQ flat.

## Filter a WAV file with noCUE

The standalone Rust tool reads a noCUE **Keep channel layout** .txt export and a stereo 16-bit PCM WAV file at 44.1–192 kHz. It writes a new WAV file without opening an audio device. Existing output files are refused. The output keeps the sample rate and frame count and drops additional metadata.

The 0.4.0 installer includes `nocue-eq.exe` beside the desktop app. The 0.3.0 download predates this tool. To build it separately from source, run `cargo build -j1 --release --locked -p nocue-headset --bin nocue-eq`. With the executable and inputs in the same directory, run

```powershell
.\nocue-eq.exe noCUE-Dialogue.txt input.wav output.wav
```

If the tool reports clipping, increase **Extra gain reduction**, download a fresh preset and choose another output filename.

## Stream stereo PCM through noCUE

Configure a playback host to run the same tool with **binary** stdin and stdout pipes. For a 48 kHz float stream, use

```text
nocue-eq.exe --stream noCUE-Dialogue.txt f32le 48000
```

Choose a **Keep channel layout** preset. Send raw stereo frames with the left sample first, followed by the right. Read the same format and frame count from stdout. Keep stderr separate for diagnostics. The host handles decoding, buffering, timing and playback. The filter opens no audio endpoint and does not capture Windows sound.

| Format | Little-endian sample | Bytes per frame |
| --- | --- | --- |
| `s16le` | Signed 16-bit integer | 4 |
| `f32le` | 32-bit float, −1 to +1 | 8 |

Use the actual rate in Hz, from 44100 to 192000. The tool checks the format argument and rate. Raw audio has no header, so it cannot detect a wrong channel count, byte order or rate. Keep WAV headers and text conversions out of the pipes.

Send small blocks and drain output as you write. Each read processes up to 256 frames and flushes all complete frames immediately. Partial frames carry over to the next read. Close stdin to finish and check the exit code. A partial final frame or an I/O error fails the stream, and earlier frames may already have reached the host. Restart for a new track, seek, preset or format change.

The streaming filter replaces non-finite float samples with zero and clamps out-of-range inputs before EQ. If a sample peak would exceed full scale after EQ, it reduces both channels together immediately, with a 50 ms recovery time constant. This sample peak limiter has no lookahead and cannot detect peaks between samples. The tool reports input corrections and overloads on stderr at the end. Reduce the source level or increase **Extra gain reduction** if these recur.

Rust hosts can use `nocue_headset::equalizer::Equalizer::from_preset(rate, text)?.into_stream()` directly. Pass successive mutable slices of `[f32; 2]` to `process`, read `counts()` for diagnostics and call `reset()` on seek or track change. The processing loop allocates no memory and performs no I/O. The existing WAV path and plain `Equalizer::process` still hard-clip over-range output and count clipped samples.

## Apply stereo EQ across Windows apps with CamillaDSP

This option uses [CamillaDSP 4.1’s WASAPI loopback](https://github.com/HEnquist/camilladsp/blob/v4.1.3/backend_wasapi.md#loopback-capture). It requires CamillaDSP and two distinct stereo **playback** devices. The spare output also plays the original audio. Use one with no speakers or headphones connected. Skip this option if you have only one output.

1. In Windows Sound, note your original default output. Set both the spare device and the headset to the same stereo rate of 44.1, 48 or 96 kHz. Turn down playback volume and disable other EQ.
2. In the editor, choose **Keep channel layout**. Open **Apply EQ across Windows apps with CamillaDSP**, enter the exact Windows playback names and select the matching rate. Check the preview. **Download .yml** includes the two device names. Save the .txt file separately if you want to reopen the EQ.
3. In the folder with CamillaDSP and the downloaded configuration, check it with `.\camilladsp.exe --check "noCUE-Headset.yml"`. Use the actual filename. Continue only if the check passes.
4. Set the spare output as the Windows default and run `.\camilladsp.exe "noCUE-Headset.yml"`. Keep it running. Apps using that output pass through the EQ to the headset. Apps playing directly on other outputs bypass this route. Processing adds latency.
5. To undo, stop CamillaDSP and restore the original Windows output. If the headset disconnects or CamillaDSP closes, apps may continue playing to the spare output until you change it back.

The [configuration](https://github.com/HEnquist/camilladsp/blob/v4.1.3/README.md#configuration) uses JSON syntax within YAML. It selects named devices in shared mode with playback loopback, stereo filters and asynchronous rate adjustment. The editor cannot inspect Windows devices or verify the route. The native filter, Web Audio preview and CamillaDSP export use peaking filters with Q 1.4. The preview applies another 6 dB of reduction for listening. Equalizer APO uses its own graphic EQ, so the response can differ.

## Apply and undo in Equalizer APO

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

## Native Windows APO prototype

This source-only experiment runs the noCUE stereo equalizer inside a Windows Audio Processing Object (APO). It uses the same ten bands, headroom, trim and linked stereo peak limiter as the noCUE stream filter. **The prototype has no effect on Windows playback.** For listening, use the [single-output options](#single-output-eq-on-windows).

From a Windows x64 source checkout with the Rust MSVC toolchain, build the DLL and run the virtual host together. This requires no receiver, headset, elevated permissions or Windows audio configuration changes.

```powershell
cargo test --locked -j1 -p nocue-audio --features apo-prototype -- --test-threads=1
cargo build --locked -j1 -p nocue-audio --features apo-prototype --examples
cargo run --locked -j1 -p nocue-audio --features apo-prototype --example apo_host
```

To test your own **Keep channel layout** export, append `-- "path\to\your-preset.txt"` to the `cargo run` command. The default is Dialogue. The host loads the matching `nocue_apo.dll` beside its executable, creates an in-memory property store and exercises the DLL through its COM interfaces. It compares synthetic audio with the stream filter at 44.1, 48, 96 and 192 kHz, including in-place buffers, separate buffers, silent blocks, non-finite samples and a reset. It also checks invalid presets, mismatched formats, discovery and teardown. A failed check exits with an error.

MSVC may report LNK4104 for the two COM exports in the generated import library. The host resolves both entry points directly from the DLL and checks that the server releases its objects.

The prototype accepts one input and one output with matching stereo float32 formats. Each instance reads the complete EQ-only preset at initialization from the system effects property store, under property key `{47050B06-9CDF-4C99-B048-A269172CEF57},2`. A missing property leaves the signal unchanged. A malformed preset fails initialization. Create a new instance to change presets.

**Deployment and removal.** The DLL has no self-registration function. Keep it in the build folder. The test exits without leaving a registered component, so no uninstall or device reset is needed. The normal noCUE installer does not include the experimental DLL or test host.

Before any playback trial, a driver developer needs to integrate the effect with a specific virtual render endpoint in an isolated Windows test system. Follow [Microsoft’s APO implementation and registration guide](https://learn.microsoft.com/en-us/windows-hardware/drivers/audio/implementing-audio-processing-objects) and [SysVAD sample](https://learn.microsoft.com/en-us/samples/microsoft/windows-driver-samples/sysvad-virtual-audio-device-driver-sample/). The remaining work includes a signed component package with endpoint-specific effect registration, validated property provisioning, nonpageable processing code and data, playback and latency checks, and a tested return to the original driver after package removal. The in-memory host cannot verify those steps.

## Scope and verification

The native EQ adapts the filter math and frequency centres from Nikola Jurkovic’s [OpenLinkHub audio engine](https://github.com/jurkovic-nikola/OpenLinkHub/blob/4bf0a064de6a4540d3480e85c2b7d1e39951d601/src/audio/audio.c) (GPL-3.0-or-later). Its [HS80 MAX driver](https://github.com/jurkovic-nikola/OpenLinkHub/blob/4bf0a064de6a4540d3480e85c2b7d1e39951d601/src/devices/hs80maxW/hs80maxW.go#L1143) applies EQ through PipeWire. The VOID ELITE Wireless USB capture for receiver `0A55` recorded no commands for EQ or 7.1. The presets stay on the PC. Where Windows delivers the recorded button events, noCUE can assign the VOID ELITE EQ press as a button. It does not cycle these files automatically.

[Sonarworks describes SoundID for Corsair](https://support.sonarworks.com/hc/en-us/articles/20425921164562-SoundID-enabled-Corsair-HS65-SURROUND-and-Corsair-HS65-WIRELESS) as an iCUE feature. We found no public interface for reading or applying those profiles. This editor does not link to SoundID or reproduce its tests.

The .txt files use [Equalizer APO commands](https://sourceforge.net/p/equalizerapo/wiki/Configuration%20reference/) and [virtual channels](https://sourceforge.net/p/equalizerapo/discussion/general/thread/dc6ef44e/). From the repository root run `node --test --test-concurrency=1 integrations/audio/test.cjs integrations/audio/listening.test.cjs` with Node.js 22 or later and `cargo test -j1 --locked -p nocue-headset -- --test-threads=1`. Tests cover simulated headset reports, frequency response, fragmented PCM reads, short writes, overload recovery, in-memory WAV files, editor controls, A/B choices, profile reuse, invalid input and export structure. Run `cargo test -j1 --locked -p nocue-audio driver_eq -- --test-threads=1` for simulated driver ranges, confirmation, readback and restoration. Live playback, host latency, CamillaDSP, Equalizer APO and headset behaviour remain unverified.
