// SPDX-License-Identifier: GPL-3.0-or-later
use std::sync::Arc;

use nocue_window::{Image, MainWindow, Page, Rgba8Pixel, SharedPixelBuffer, ShellData};

#[test]
fn controller_handlers_can_rebind_during_dispatch_and_release_the_window() {
    let first = MainWindow::default();
    let second = MainWindow::default();
    let shell = first.global::<ShellData>();
    let weak = first.as_weak();
    shell.on_open(move |page| {
        let data = weak.upgrade().unwrap().global::<ShellData>();
        data.set_page(page);
        let owner = weak.upgrade().unwrap().as_weak();
        data.on_open(move |_| owner.upgrade().unwrap().global::<ShellData>().set_page(Page::Settings));
    });
    shell.invoke_open(Page::Cooling);
    assert_eq!(shell.get_page(), Page::Cooling);
    shell.invoke_open(Page::Screen);
    assert_eq!(shell.get_page(), Page::Settings);
    assert_eq!(second.global::<ShellData>().get_page(), Page::Home);
    let weak = first.as_weak();
    drop(first);
    assert!(weak.upgrade().is_none());
}

#[test]
fn gpui_receives_straight_bgra_without_modifying_the_shared_artwork() {
    let mut pixels = SharedPixelBuffer::new(1, 1);
    pixels.make_mut_slice()[0] = Rgba8Pixel::new(85, 30, 5, 85);
    let art = Image::from_rgba8_premultiplied(pixels.clone());
    let rendered = art.render_image().unwrap();
    assert_eq!(rendered.as_bytes(0).unwrap(), &[15, 90, 255, 85]);
    assert!(Arc::ptr_eq(&rendered, &art.clone().render_image().unwrap()));
    let icon = Image::from_rgba8(pixels.clone());
    assert_eq!(icon.render_image().unwrap().as_bytes(0).unwrap(), &[5, 30, 85, 85]);
    pixels.make_mut_slice()[0] = Rgba8Pixel::default();
    assert_eq!(icon.to_rgba8().unwrap().as_slice()[0].r, 85);
    assert!(Image::default().render_image().is_none());
}
