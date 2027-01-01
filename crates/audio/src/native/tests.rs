// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

#[test]
fn selection_uses_only_distinct_current_ids() {
    let outputs = [("a".into(), 1), ("b".into(), 2)];
    assert_eq!(select(&outputs, "b", "a"), Ok((&2, &1)));
    assert!(select(&outputs, "a", "a").is_err());
    assert!(select(&outputs, "gone", "a").is_err());
    assert!(select(&outputs, "b", "gone").is_err());
    assert!(select(&outputs, "a\0b", "b").is_err());
}

#[test]
fn silent_discontinuity_clears_only_the_reported_frames_without_reading_data() {
    let mut scratch = [[1.0; 2]; 3];
    let flags = (AUDCLNT_BUFFERFLAGS_SILENT.0 | AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0) as u32;
    // SAFETY: Silent packets require no data pointer.
    let packet = unsafe { copy_packet(&mut scratch, ptr::null(), 2, flags) };
    assert_eq!(packet, Some(([[0.0; 2]; 2].as_slice(), true)));
    assert_eq!(scratch.last(), Some(&[1.0; 2]));
}

#[test]
fn byte_aligned_stereo_is_copied_in_channel_order() {
    #[repr(align(4))]
    struct Bytes([u8; 9]);
    let source = Bytes([0, 0, 0, 128, 63, 0, 0, 128, 191]); // prefix, 1.0, -1.0
    let mut scratch = [[0.0; 2]; 1];
    // SAFETY: Eight bytes of stereo float data follow the prefix, separate from scratch.
    let packet = unsafe { copy_packet(&mut scratch, source.0.as_ptr().add(1), 1, 0) };
    assert_eq!(packet, Some(([[1.0, -1.0]].as_slice(), false)));
}

#[test]
fn missing_or_oversized_capture_data_is_rejected() {
    let mut scratch = [[1.0; 2]; 2];
    // SAFETY: Null data is explicitly handled, and a silent packet requires no data.
    unsafe {
        assert!(copy_packet(&mut scratch, ptr::null(), 1, 0).is_none());
        assert!(copy_packet(&mut scratch, ptr::null(), u32::MAX, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32).is_none());
    }
    assert_eq!(scratch, [[1.0; 2]; 2]);
}

#[test]
fn render_writes_only_free_space_and_rejects_bad_padding() {
    let mut playback = [[0.0; 2]; 8];
    assert_eq!(writable(&mut playback, 0).map(|s| s.len()), Ok(8));
    assert_eq!(writable(&mut playback, 3).map(|s| s.len()), Ok(5));
    assert_eq!(writable(&mut playback, 8).map(|s| s.len()), Ok(0));
    assert!(writable(&mut playback, u32::MAX).is_err());
}
