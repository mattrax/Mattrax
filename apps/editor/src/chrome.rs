//! The window's top band: the window's own controls, the app menu's button and the caption colour, per platform.

use rune::{Color, Cx, Titlebar};
use rune_kit::Kit;

use crate::state::State;

pub const BAND: f32 = 48.0;
pub const FRAME: f32 = 8.0;
pub const CAPTION_ROW: f32 = 44.0;
const TRAFFIC_LIGHTS: (f32, f32) = (20.0, 25.0);
const CAPTION_LUMINANCE: f32 = 0.179;
const MENU_INSET: f32 = 8.0;
pub const MENU_BUTTON: f32 = 28.0;
const MENU_GAP: f32 = 4.0;
const TOGGLE_EDGE: f32 = 12.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    MacOs,
    Windows,
    Linux,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frame {
    Traffic,
    Caption,
    Native,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chrome {
    pub frame: Frame,
    pub app_menu: bool,
}

pub fn platform() -> Platform {
    match () {
        _ if cfg!(target_os = "macos") => Platform::MacOs,
        _ if cfg!(target_os = "windows") => Platform::Windows,
        _ => Platform::Linux,
    }
}

pub fn plan(platform: Platform, own_frame: bool) -> Chrome {
    match (platform, own_frame) {
        (Platform::MacOs, _) => Chrome {
            frame: Frame::Traffic,
            app_menu: false,
        },
        (Platform::Windows, _) | (Platform::Linux, true) => Chrome {
            frame: Frame::Caption,
            app_menu: true,
        },
        (Platform::Linux, false) => Chrome {
            frame: Frame::Native,
            app_menu: true,
        },
    }
}

pub fn toggle_edge(chrome: Chrome) -> f32 {
    match chrome.frame {
        Frame::Native => MENU_INSET + MENU_BUTTON + MENU_GAP,
        Frame::Traffic | Frame::Caption => TOGGLE_EDGE,
    }
}

pub fn menu_origin() -> (f32, f32) {
    (MENU_INSET, FRAME + (BAND - MENU_BUTTON) / 2.0)
}

pub fn caption_row(chrome: Chrome) -> bool {
    chrome.frame == Frame::Caption
}

pub fn lights_inset(chrome: Chrome, titlebar_inset: f32) -> f32 {
    match chrome.frame {
        Frame::Traffic => titlebar_inset,
        Frame::Caption | Frame::Native => 0.0,
    }
}

pub fn titlebar(chrome: Chrome) -> Titlebar {
    match chrome.frame {
        Frame::Traffic => Titlebar::new(BAND).traffic_lights(TRAFFIC_LIGHTS.0, TRAFFIC_LIGHTS.1),
        Frame::Caption | Frame::Native => Titlebar::new(BAND),
    }
}

pub fn apply(cx: &mut Cx<State>, chrome: Chrome, k: &Kit) {
    match chrome.frame {
        Frame::Traffic => cx.set_titlebar(titlebar(chrome)),
        Frame::Caption => {
            cx.titlebar_height(CAPTION_ROW);
            cx.caption_color(caption_color(k.c.bg_deep));
        }
        Frame::Native => {}
    }
}

pub fn caption_color(bg: Color) -> Color {
    match bg.luminance() < CAPTION_LUMINANCE {
        true => Color::WHITE,
        false => Color::BLACK,
    }
}
