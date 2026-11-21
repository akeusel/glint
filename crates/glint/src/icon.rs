//! Tray icon drawn at runtime (anti-aliased disc in the current color), so the
//! exe needs no resource compiler and the icon always reflects the lighting.

use std::f32::consts::TAU;
use std::mem::{size_of, zeroed};
use std::ptr::null_mut;

use glint_core::{Effect, Rgb};
use windows_sys::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, GetSystemMetrics, HICON, ICONINFO, SM_CXSMICON};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Style {
    Solid(Rgb),
    Rainbow,
    Off,
}

impl Style {
    pub fn for_effect(e: &Effect) -> Self {
        match e {
            Effect::Off => Self::Off,
            Effect::Spectrum { .. } | Effect::Wave { .. } => Self::Rainbow,
            Effect::Static { color } | Effect::Breathing { color, .. } => {
                if color.r.max(color.g).max(color.b) < 24 {
                    Self::Off
                } else {
                    Self::Solid(*color)
                }
            }
        }
    }
}

/// ARGB pixels (straight alpha), top-down, `size × size`.
fn draw(style: Style, size: usize) -> Vec<u32> {
    let c = size as f32 / 2.0;
    let outer = c - 0.75;
    let ring = (size as f32 / 8.0).max(1.5);
    let mut px = vec![0u32; size * size];
    for (i, p) in px.iter_mut().enumerate() {
        let (dx, dy) = ((i % size) as f32 + 0.5 - c, (i / size) as f32 + 0.5 - c);
        let d = (dx * dx + dy * dy).sqrt();
        let mut a = (outer - d + 0.5).clamp(0.0, 1.0);
        let color = match style {
            Style::Solid(col) => col,
            Style::Rainbow => Rgb::from_hsv(dy.atan2(dx) / TAU, 1.0, 1.0),
            Style::Off => {
                a *= (d - (outer - ring) + 0.5).clamp(0.0, 1.0); // hollow ring
                Rgb::new(150, 150, 150)
            }
        };
        let alpha = (a * 255.0 + 0.5) as u32;
        *p = alpha << 24 | color.to_u32();
    }
    px
}

/// Creates a small-icon-sized `HICON`. The caller owns it (`DestroyIcon`).
pub fn create(style: Style) -> HICON {
    // SAFETY: standard DIB-section icon creation; GDI objects are freed after
    // `CreateIconIndirect` copied them.
    unsafe {
        let size = GetSystemMetrics(SM_CXSMICON).clamp(16, 64) as usize;
        let pixels = draw(style, size);

        let mut bmi: BITMAPINFO = zeroed();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size as i32,
            biHeight: -(size as i32), // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..zeroed()
        };
        let mut bits = null_mut();
        let color = CreateDIBSection(null_mut(), &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if color.is_null() || bits.is_null() {
            return null_mut();
        }
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u32>(), pixels.len());

        // 1-bpp mask, rows padded to 16 bits; all zero = use the alpha channel.
        let mask_bits = vec![0u8; size.div_ceil(16) * 2 * size];
        let mask = CreateBitmap(size as i32, size as i32, 1, 1, mask_bits.as_ptr().cast());

        let info = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&info);
        DeleteObject(mask);
        DeleteObject(color);
        icon
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disc_is_opaque_in_the_middle_and_clear_in_corners() {
        let px = draw(Style::Solid(Rgb::new(255, 0, 0)), 16);
        assert_eq!(px[8 * 16 + 8], 0xFFFF_0000);
        assert_eq!(px[0] >> 24, 0);
        let ring = draw(Style::Off, 16);
        assert_eq!(ring[8 * 16 + 8] >> 24, 0, "off icon is hollow");
    }
}
