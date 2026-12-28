//! Tells an RDP server how the displays are arranged, so that it can give each one its own part of
//! the desktop: when connecting, and later over the display control channel.

use ironrdp::{
    displaycontrol::pdu::{
        DeviceScaleFactor, DisplayControlMonitorLayout, MonitorLayoutEntry, MonitorOrientation,
    },
    pdu::gcc::{
        self, ClientMonitorData, ClientMonitorExtendedData, ExtendedMonitorInfo, Monitor,
        MonitorFlags, MONITOR_COUNT_MAX,
    },
};

use crate::displays::Display;

/// The same displays, measured from the primary one as RDP wants. `None` if it can't have them like
/// this, and the desktop has to be one large one instead.
fn arrange(displays: &[Display]) -> Option<Vec<Display>> {
    let primary = displays.iter().find(|d| d.primary)?;
    if !(2..=MONITOR_COUNT_MAX).contains(&displays.len()) {
        return None;
    }
    let mut out: Vec<Display> = displays
        .iter()
        .map(|d| Display {
            x: d.x - primary.x,
            y: d.y - primary.y,
            // Has to be even.
            width: d.width & !1,
            scale: d.scale.clamp(100, 500),
            ..*d
        })
        .collect();
    // Some servers take the first one as the primary, whatever the flags say.
    out.sort_by_key(|d| !d.primary);
    Some(out)
}

fn device_scale(scale: u16) -> DeviceScaleFactor {
    DeviceScaleFactor::from_desktop_scale_factor(scale.into())
}

/// For the display control channel.
pub fn layout(displays: &[Display]) -> Option<DisplayControlMonitorLayout> {
    let entry = |d: &Display| {
        let entry = if d.primary {
            MonitorLayoutEntry::new_primary(d.width, d.height).ok()?
        } else {
            MonitorLayoutEntry::new_secondary(d.width, d.height)
                .ok()?
                .with_position(d.x, d.y)
                .ok()?
        };
        entry
            .with_orientation(if d.width < d.height {
                MonitorOrientation::Portrait
            } else {
                MonitorOrientation::Landscape
            })
            .with_desktop_scale_factor(d.scale.into())
            .ok()
            .map(|entry| entry.with_device_scale_factor(device_scale(d.scale)))
    };
    let entries: Option<Vec<_>> = arrange(displays)?.iter().map(entry).collect();
    DisplayControlMonitorLayout::new(&entries?).ok()
}

/// For connecting.
pub fn blocks(displays: &[Display]) -> Option<(ClientMonitorData, ClientMonitorExtendedData)> {
    // Has the same limits.
    layout(displays)?;
    let displays = arrange(displays)?;
    let monitors = displays
        .iter()
        .map(|d| Monitor {
            left: d.x,
            top: d.y,
            // The last pixel, not the one after it.
            right: d.x + d.width as i32 - 1,
            bottom: d.y + d.height as i32 - 1,
            flags: if d.primary {
                MonitorFlags::PRIMARY
            } else {
                MonitorFlags::empty()
            },
        })
        .collect();
    let extended_monitors_info = displays
        .iter()
        .map(|d| ExtendedMonitorInfo {
            // Unknown, which servers accept.
            physical_width: 0,
            physical_height: 0,
            orientation: if d.width < d.height {
                gcc::MonitorOrientation::Portrait
            } else {
                gcc::MonitorOrientation::Landscape
            },
            desktop_scale_factor: d.scale.into(),
            device_scale_factor: device_scale(d.scale).value(),
        })
        .collect();
    Some((
        ClientMonitorData { monitors },
        ClientMonitorExtendedData {
            extended_monitors_info,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(x: i32, y: i32, width: u32, height: u32, scale: u16, primary: bool) -> Display {
        Display {
            x,
            y,
            width,
            height,
            scale,
            primary,
        }
    }

    #[test]
    fn measures_from_the_primary_display() {
        let displays = [
            display(0, 0, 1920, 1080, 100, false),
            display(1920, 200, 1080, 1920, 150, true),
        ];
        let (data, extended) = blocks(&displays).unwrap();
        let [first, second] = data.monitors.as_slice() else {
            panic!("two monitors");
        };
        assert_eq!(
            (first.left, first.top, first.right, first.bottom),
            (0, 0, 1079, 1919)
        );
        assert_eq!(first.flags, MonitorFlags::PRIMARY);
        assert_eq!(
            (second.left, second.top, second.right, second.bottom),
            (-1920, -200, -1, 879)
        );
        assert_eq!(extended.extended_monitors_info[0].desktop_scale_factor, 150);

        let layout = layout(&displays).unwrap();
        assert_eq!(layout.desktop_size(), (3000, 2120));
        assert!(layout.monitors()[0].is_primary());
    }

    #[test]
    fn refuses_what_rdp_cannot_describe() {
        let main = display(0, 0, 1920, 1080, 100, true);
        assert!(blocks(&[main]).is_none());
        // Apart, on top of each other, and none of them primary.
        for other in [
            display(3000, 0, 1920, 1080, 100, false),
            display(100, 0, 1920, 1080, 100, false),
        ] {
            assert!(blocks(&[main, other]).is_none(), "{other:?}");
        }
        let other = display(1920, 0, 1367, 1080, 100, false);
        let (data, _) = blocks(&[main, other]).unwrap();
        assert_eq!(data.monitors[1].right, 1920 + 1366 - 1);
        assert!(blocks(&[other, other]).is_none());
    }
}
