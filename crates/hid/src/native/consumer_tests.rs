// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use windows::Win32::Devices::HumanInterfaceDevice::{HIDP_STATUS_BUFFER_TOO_SMALL, HIDP_STATUS_INCOMPATIBLE_REPORT_ID};

#[test]
fn only_consumer_button_reports_can_press_or_release() {
    let ids = consumer_report_ids(2, |buttons, count| {
        assert_eq!(*count, 2);
        buttons[0].UsagePage = 0xff00;
        buttons[0].ReportID = 1;
        buttons[1].UsagePage = 12;
        buttons[1].ReportID = 2;
        HIDP_STATUS_SUCCESS
    })
    .unwrap();
    assert_eq!(ids, [2]);
    let report = [2, 0x81, 0];
    let pressed = decode_consumer(&report, 3, &ids, 4, |input, usages, count| {
        assert_eq!(input, report);
        assert_eq!(*count, 4);
        assert_eq!(usages.len(), 4);
        input.fill(0);
        usages[..2].copy_from_slice(&[0xe9, 0xcd]);
        *count = 2;
        HIDP_STATUS_SUCCESS
    });
    assert_eq!(pressed, Some(vec![0xe9, 0xcd]));
    assert_eq!(report, [2, 0x81, 0]);
    assert_eq!(decode_consumer(&[1, 0, 0], 3, &ids, 4, |_, _, _| unreachable!()), None);
    for id in [0, 2] {
        let release = decode_consumer(&[id, 0, 0], 3, &[id], 4, |_, _, count| {
            *count = 0;
            HIDP_STATUS_SUCCESS
        });
        assert_eq!(release, Some(vec![]));
    }
}

#[test]
fn failed_or_partial_parses_never_signal_release() {
    for (status, used) in [(HIDP_STATUS_INCOMPATIBLE_REPORT_ID, 0), (HIDP_STATUS_BUFFER_TOO_SMALL, 2), (HIDP_STATUS_SUCCESS, 3)] {
        let invalid = decode_consumer(&[0, 0], 2, &[0], 2, |_, _, count| {
            *count = used;
            status
        });
        assert_eq!(invalid, None);
    }
}

#[test]
fn unsupported_descriptors_and_bad_lengths_are_rejected_before_parsing() {
    for count in [0, 1025, u16::MAX] {
        assert_eq!(consumer_report_ids(count, |_, _| unreachable!()), None);
    }
    assert_eq!(consumer_report_ids(1, |_, _| HIDP_STATUS_SUCCESS), None);
    assert_eq!(consumer_report_ids(1, |_, _| HIDP_STATUS_BUFFER_TOO_SMALL), None);
    for used in [0, 2] {
        let ids = consumer_report_ids(1, |buttons, count| {
            buttons[0].UsagePage = 12;
            *count = used;
            HIDP_STATUS_SUCCESS
        });
        assert_eq!(ids, None);
    }
    for capacity in [0, 1025, u32::MAX] {
        assert_eq!(decode_consumer(&[0, 0], 2, &[0], capacity, |_, _, _| unreachable!()), None);
    }
    for (actual, expected) in [(0, 0), (1, 1), (2, 3), (4, 3), (1025, 1025)] {
        assert_eq!(decode_consumer(&vec![0; actual], expected, &[0], 2, |_, _, _| unreachable!()), None);
    }
}
