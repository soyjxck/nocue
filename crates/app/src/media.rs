// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared rows and CPU artwork for the GPUI renderer and Windows tray.
use gpui::{BgraImage, ImageFrame, RenderImage};
use std::{
    cell::{OnceCell, RefCell},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

#[derive(Clone, Debug, PartialEq)]
pub struct ModelRc<T>(Rc<RefCell<Vec<T>>>);
impl<T> Default for ModelRc<T> {
    fn default() -> Self {
        Self(Rc::default())
    }
}
impl<T> FromIterator<T> for ModelRc<T> {
    fn from_iter<I: IntoIterator<Item = T>>(items: I) -> Self {
        Self(Rc::new(RefCell::new(items.into_iter().collect())))
    }
}
impl<T: Clone> ModelRc<T> {
    pub fn row_count(&self) -> usize {
        self.0.borrow().len()
    }
    pub fn row_data(&self, i: usize) -> Option<T> {
        self.0.borrow().get(i).cloned()
    }
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = T> + ExactSizeIterator {
        self.0.borrow().clone().into_iter()
    }
    pub fn update(&self, items: impl IntoIterator<Item = T>)
    where
        T: PartialEq,
    {
        let mut rows = self.0.borrow_mut();
        let mut count = 0;
        for row in items {
            match rows.get_mut(count) {
                Some(old) if *old != row => *old = row,
                None => rows.push(row),
                _ => {}
            }
            count += 1;
        }
        rows.truncate(count);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Color(u8, u8, u8);
impl Color {
    pub const fn from_rgb_u8(r: u8, g: u8, b: u8) -> Self {
        Self(r, g, b)
    }
    pub const fn hex(rgb: u32) -> Self {
        Self((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
    }
    pub fn red(self) -> u8 {
        self.0
    }
    pub fn green(self) -> u8 {
        self.1
    }
    pub fn blue(self) -> u8 {
        self.2
    }
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Rgba8Pixel {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}
impl Rgba8Pixel {
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rgb8Pixel {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}
impl Rgb8Pixel {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImageSize {
    pub width: u32,
    pub height: u32,
}
#[derive(Clone)]
pub struct SharedPixelBuffer<T> {
    size: ImageSize,
    pixels: Rc<Vec<T>>,
}
impl<T: Default + Clone> SharedPixelBuffer<T> {
    pub fn new(width: u32, height: u32) -> Self {
        Self { size: ImageSize { width, height }, pixels: Rc::new(vec![T::default(); width as usize * height as usize]) }
    }
    pub fn width(&self) -> u32 {
        self.size.width
    }
    pub fn height(&self) -> u32 {
        self.size.height
    }
    pub fn make_mut_slice(&mut self) -> &mut [T] {
        Rc::make_mut(&mut self.pixels).as_mut_slice()
    }
    pub fn as_slice(&self) -> &[T] {
        self.pixels.as_slice()
    }
    pub fn make_mut_bytes(&mut self) -> &mut [u8]
    where
        T: bytemuck::Pod,
    {
        bytemuck::cast_slice_mut(self.make_mut_slice())
    }
}

enum Artwork {
    Rgb(SharedPixelBuffer<Rgb8Pixel>),
    Straight(SharedPixelBuffer<Rgba8Pixel>),
    Premultiplied(SharedPixelBuffer<Rgba8Pixel>),
}
struct Bitmap {
    pixels: Artwork,
    render: OnceCell<Arc<RenderImage>>,
}
#[derive(Clone, Default)]
pub struct Image(Option<Rc<Bitmap>>);
impl PartialEq for Image {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (None, None) => true,
            (Some(a), Some(b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }
}
impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.size().fmt(f)
    }
}
impl Image {
    fn new(pixels: Artwork) -> Self {
        Self(Some(Rc::new(Bitmap { pixels, render: OnceCell::new() })))
    }
    pub fn from_rgb8(p: SharedPixelBuffer<Rgb8Pixel>) -> Self {
        Self::new(Artwork::Rgb(p))
    }
    pub fn from_rgba8(p: SharedPixelBuffer<Rgba8Pixel>) -> Self {
        Self::new(Artwork::Straight(p))
    }
    pub fn from_rgba8_premultiplied(p: SharedPixelBuffer<Rgba8Pixel>) -> Self {
        Self::new(Artwork::Premultiplied(p))
    }
    pub fn to_rgb8(&self) -> Option<SharedPixelBuffer<Rgb8Pixel>> {
        if let Artwork::Rgb(p) = &self.0.as_ref()?.pixels { Some(p.clone()) } else { None }
    }
    pub fn to_rgba8(&self) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
        if let Artwork::Straight(p) = &self.0.as_ref()?.pixels { Some(p.clone()) } else { None }
    }
    pub fn to_rgba8_premultiplied(&self) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
        if let Artwork::Premultiplied(p) = &self.0.as_ref()?.pixels { Some(p.clone()) } else { None }
    }
    pub fn size(&self) -> ImageSize {
        match self.0.as_ref().map(|i| &i.pixels) {
            Some(Artwork::Rgb(p)) => p.size,
            Some(Artwork::Straight(p) | Artwork::Premultiplied(p)) => p.size,
            None => ImageSize::default(),
        }
    }
    /// GPUI accepts straight BGRA. Keep one renderer image per piece of
    /// artwork so unchanged pictures keep the same atlas key across frames.
    pub fn render_image(&self) -> Option<Arc<RenderImage>> {
        let bitmap = self.0.as_ref()?;
        if let Some(frame) = bitmap.render.get() {
            return Some(frame.clone());
        }
        let ImageSize { width, height } = self.size();
        let image = match &bitmap.pixels {
            Artwork::Rgb(p) => BgraImage::from_bgra(width, height, p.as_slice().iter().flat_map(|p| [p.b, p.g, p.r, 255]).collect()),
            Artwork::Straight(p) | Artwork::Premultiplied(p) => {
                let bytes = p.as_slice().iter().flat_map(|p| [p.b, p.g, p.r, p.a]).collect();
                if matches!(bitmap.pixels, Artwork::Premultiplied(_)) {
                    BgraImage::from_premultiplied_bgra(width, height, bytes)
                } else {
                    BgraImage::from_bgra(width, height, bytes)
                }
            }
        }
        .ok()?;
        Some(bitmap.render.get_or_init(|| Arc::new(RenderImage::from_frames([ImageFrame { image, delay: Duration::ZERO }]))).clone())
    }
}
