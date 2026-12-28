//! This computer's displays, for showing a desktop on all of them.

use serde::Serialize;
use tauri::AppHandle;

/// In real pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Display {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    /// In percent.
    pub scale: u16,
    pub primary: bool,
}

/// The displays as they are arranged in the system's settings.
#[tauri::command]
pub fn displays(app: AppHandle) -> Vec<Display> {
    // For tests, so that they don't depend on what is plugged in.
    if let Ok(text) = std::env::var("GANGWAY_DISPLAYS") {
        return parse(&text);
    }
    let Ok(monitors) = app.available_monitors() else {
        return Vec::new();
    };
    let primary = app
        .primary_monitor()
        .ok()
        .flatten()
        .map(|m| (m.position().x, m.position().y));
    monitors
        .iter()
        .map(|m| Display {
            x: m.position().x,
            y: m.position().y,
            width: m.size().width,
            height: m.size().height,
            scale: (m.scale_factor() * 100.0).round() as u16,
            primary: Some((m.position().x, m.position().y)) == primary,
        })
        .collect()
}

/// `x,y,width,height,scale` for each display, with `;` between them. The first is the primary one.
fn parse(text: &str) -> Vec<Display> {
    let display = |(at, text): (usize, &str)| {
        let n: Vec<i32> = text.split(',').filter_map(|n| n.parse().ok()).collect();
        let &[x, y, width, height, scale] = n.as_slice() else {
            return None;
        };
        Some(Display {
            x,
            y,
            width: width.try_into().ok()?,
            height: height.try_into().ok()?,
            scale: scale.try_into().ok()?,
            primary: at == 0,
        })
    };
    text.split(';').enumerate().filter_map(display).collect()
}

/// Left, top, width and height of the smallest rectangle around them.
pub fn around(displays: &[Display]) -> Option<(i32, i32, u32, u32)> {
    let left = displays.iter().map(|d| d.x).min()?;
    let top = displays.iter().map(|d| d.y).min()?;
    let right = displays.iter().map(|d| d.x + d.width as i32).max()?;
    let bottom = displays.iter().map(|d| d.y + d.height as i32).max()?;
    Some((left, top, (right - left) as u32, (bottom - top) as u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_rectangle_around_displays() {
        let displays = parse("0,0,3440,1440,100;3440,-200,2560,1440,150;-1080,100,1080,1920,100");
        assert_eq!(displays.len(), 3);
        assert!(displays[0].primary && !displays[1].primary);
        assert_eq!(around(&displays), Some((-1080, -200, 7080, 2220)));
        assert_eq!(around(&[]), None);
        assert!(parse("nonsense;1,2,3").is_empty());
    }
}
