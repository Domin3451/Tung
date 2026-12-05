//! Full Mouse & Keyboard support for `larp` (`LARP_CONTROLS=auto|mnk|pad`).
//!
//! - Raw Input (`WM_INPUT`) mouse look mapped smoothly to the right analog stick
//! - Mouse buttons: LMB = Right Trigger (Shoot/Gas), RMB = Left Trigger (Aim/Brake),
//!   MMB = Right Stick Click, XButton1 = LB, XButton2 = RB
//! - Scroll wheel (`WM_MOUSEWHEEL`) for weapon/radio cycling (`LARP_WHEEL_SENS`, `LARP_WHEEL_SCROLL_INVERT`)
//! - Natural PC GTA keybinds + customizable `controls.ini` beside `larp`
//! - Auto cursor capture on window click (when in `mnk` mode or no controller used),
//!   auto release on focus loss, `F10` menu open, or `Alt+Tab`

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::time::Instant;

use super::{
    A, B, DOWN, LEFT, LEFT_SHOULDER, LEFT_STICK, MENU, PadState, RIGHT, RIGHT_SHOULDER, RIGHT_STICK,
    UP, VIEW, X, Y, KeyState,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ControlsMode {
    Auto,
    Mnk,
    Pad,
}

pub fn controls_mode() -> ControlsMode {
    static MODE: OnceLock<ControlsMode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let v = std::env::var("LARP_CONTROLS")
            .or_else(|_| std::env::var("DARNER_CONTROLS"))
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        match v.as_str() {
            "mnk" | "kbm" | "kb" | "mouse" | "keyboard" => ControlsMode::Mnk,
            "pad" | "controller" | "gamepad" => ControlsMode::Pad,
            _ => ControlsMode::Auto,
        }
    })
}

pub fn mnk_enabled() -> bool {
    controls_mode() != ControlsMode::Pad
}

static RAW_DX: AtomicI32 = AtomicI32::new(0);
static RAW_DY: AtomicI32 = AtomicI32::new(0);

/// Where the player sits: on foot (or a passenger), at a vehicle's wheel, or at an
/// aircraft's controls.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Seat {
    OnFoot,
    Driver,
    /// On a bicycle's saddle (pedalled: its own keys).
    Cyclist,
    Pilot,
    /// The title's pause menu, map or a loading screen.
    Menu,
}

/// At the wheel the keys of move forward and back are the accelerator and the brake (the
/// triggers), as Darner has them; at an aircraft's controls the throttle.
static SEAT_CHECK: OnceLock<fn() -> Seat> = OnceLock::new();

/// Gives the check of the player's seat (`apps/larp` `seat`, which knows the build).
pub fn set_seat_check(check: fn() -> Seat) {
    let _ = SEAT_CHECK.set(check);
}

fn seat() -> Seat {
    SEAT_CHECK.get().map_or(Seat::OnFoot, |check| check())
}

/// `invert_y` from `controls.ini` / `LARP_MOUSE_INVERT_Y`.
pub fn mouse_invert_y() -> bool {
    let _ = load_config();
    INVERT_Y.load(Ordering::Relaxed)
}
static WHEEL_ACCUM: AtomicI32 = AtomicI32::new(0);
static MOUSE_BUTTONS: AtomicU32 = AtomicU32::new(0);
static CAPTURED: AtomicBool = AtomicBool::new(false);
static REGISTERED: AtomicBool = AtomicBool::new(false);
static SENS_BITS: AtomicU32 = AtomicU32::new(0);
static INVERT_Y: AtomicBool = AtomicBool::new(false);
static WHEEL_INVERT: AtomicBool = AtomicBool::new(false);
static VEHICLE_AUTO_CENTER: AtomicBool = AtomicBool::new(true);

const MB_LEFT: u32 = 1 << 0;
const MB_RIGHT: u32 = 1 << 1;
const MB_MIDDLE: u32 = 1 << 2;
const MB_X1: u32 = 1 << 3;
const MB_X2: u32 = 1 << 4;

/// What a rebindable action drives on the stand-in pad.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Drives {
    Button(u32),
    LeftTrigger,
    RightTrigger,
    MoveUp,
    MoveDown,
    MoveLeft,
    MoveRight,
    /// Seated: the left stick forward (lean forward, nose down).
    LeanForward,
    /// Seated: the left stick back (lean back, nose up).
    LeanBack,
}

/// Where an action's keys do what it does: everywhere but where another action takes
/// them, or only there, where they do that and nothing else.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scope {
    Always,
    /// At a vehicle's wheel (and on a bicycle, but for the handbrake).
    Driving,
    /// On a bicycle.
    Cycling,
    /// At an aircraft's controls.
    Flying,
    /// In the title's menus and on its map.
    Menu,
}

/// An action of the mouse and keyboard controls: its name in `controls.ini` (Darner's
/// `bindings.ini` names), what the menu calls it, the other names `controls.ini` may give
/// it (larp's older ones), its keys by default, and what it drives.
pub struct Action {
    pub name: &'static str,
    pub label: &'static str,
    pub about: &'static str,
    aliases: &'static [&'static str],
    pub default: &'static [u8],
    drives: Drives,
    prompt: larp_core::pad::PadControl,
    /// Where its keys do this.
    pub scope: Scope,
}

macro_rules! action {
    ($name:literal, $label:literal, $about:literal, [$($alias:literal),*], [$($key:expr),*], $drives:expr, $prompt:ident) => {
        Action {
            name: $name,
            label: $label,
            about: $about,
            aliases: &[$($alias),*],
            default: &[$($key),*],
            drives: $drives,
            prompt: larp_core::pad::PadControl::$prompt,
            scope: Scope::Always,
        }
    };
    ($scope:ident $name:literal, $label:literal, $about:literal, [$($alias:literal),*], [$($key:expr),*], $drives:expr, $prompt:ident) => {
        Action {
            name: $name,
            label: $label,
            about: $about,
            aliases: &[$($alias),*],
            default: &[$($key),*],
            drives: $drives,
            prompt: larp_core::pad::PadControl::$prompt,
            scope: Scope::$scope,
        }
    };
}

/// Every rebindable action, in the menu's order. Mouse buttons are virtual keys 1 (left),
/// 2 (right), 4 (middle), 5 and 6 (the side buttons).
pub const ACTIONS: &[Action] = &[
    action!("MoveUp", "Move forward", "Left stick up; accelerate while driving.", ["moveup", "move_up"], [b'W'], Drives::MoveUp, LeftStickUp),
    action!("MoveDown", "Move back", "Left stick down; brake and reverse while driving.", ["movedown", "move_down"], [b'S'], Drives::MoveDown, LeftStickDown),
    action!("MoveLeft", "Move left", "Left stick left: strafe, steer left.", ["moveleft", "move_left"], [b'A'], Drives::MoveLeft, LeftStickLeft),
    action!("MoveRight", "Move right", "Left stick right: strafe, steer right.", ["moveright", "move_right"], [b'D'], Drives::MoveRight, LeftStickRight),
    action!("RT", "Shoot (RT)", "Right trigger: shoot; accelerate in a vehicle.", ["rt", "shoot_key"], [0x01], Drives::RightTrigger, RightTrigger),
    action!("LT", "Aim / interact (LT)", "Left trigger: aim, interact when held; brake in a vehicle.", ["lt", "aim_key"], [0x02], Drives::LeftTrigger, LeftTrigger),
    action!("A", "Jump / climb (A)", "The pad's A: jump and climb; confirm in menus.", ["a", "jump"], [0x20], Drives::Button(A), A),
    action!("B", "Crouch / rest (B)", "The pad's B: crouch, rest when held; back in menus.", ["b", "crouch"], [b'C', 0x11], Drives::Button(B), B),
    action!("X", "Melee (X)", "The pad's X: melee.", ["x", "melee", "reload"], [b'R'], Drives::Button(X), X),
    action!("Y", "Interact / vehicle (Y)", "The pad's Y: interact, enter and leave vehicles.", ["y", "enter_vehicle"], [b'F', b'E'], Drives::Button(Y), Y),
    action!("LB", "Loadout / holster (LB)", "The pad's left bumper: holster, the loadout when held.", ["lb", "weapon_wheel"], [0x09, 0x05], Drives::Button(LEFT_SHOULDER), LeftShoulder),
    action!("RB", "Cover (RB)", "The pad's right bumper: cover.", ["rb", "cover"], [b'Q'], Drives::Button(RIGHT_SHOULDER), RightShoulder),
    action!("LS", "Run / sprint (LS)", "Pressing the left stick in: run, again to sprint.", ["ls", "sprint"], [0x10], Drives::Button(LEFT_STICK), LeftStick),
    action!("RS", "Look behind (RS)", "Pressing the right stick in: look behind when held.", ["rs", "look_behind"], [0x04], Drives::Button(RIGHT_STICK), RightStick),
    action!("Focus", "Focus (LS + RS)", "Both sticks pressed in together: focus on what is picked out.", ["focus"], [0x06], Drives::Button(LEFT_STICK | RIGHT_STICK), LeftStick),
    action!("Camera", "Change camera (d-pad down + X)", "Holds d-pad down and presses X: the next camera view.", ["camera"], [b'V'], Drives::Button(DOWN | X), Down),
    action!("Menu", "Pause (Menu)", "The pad's Menu: the pause menu.", ["menu", "start"], [0x1B], Drives::Button(MENU), Menu),
    action!("View", "Map (View)", "The pad's View: the map.", ["view", "back", "select", "map"], [b'M'], Drives::Button(VIEW), View),
    action!("DpadUp", "Phone (d-pad up)", "The pad's d-pad up: the phone.", ["dpadup", "dpad_up"], [0x26], Drives::Button(UP), Up),
    action!("DpadDown", "Objective (d-pad down)", "The pad's d-pad down: objective, minimap, quick navigation.", ["dpaddown", "dpad_down"], [0x28, b'Z'], Drives::Button(DOWN), Down),
    action!("DpadLeft", "Radio (d-pad left)", "The pad's d-pad left: the radio.", ["dpadleft", "dpad_left"], [0x25], Drives::Button(LEFT), Left),
    action!("DpadRight", "Explosives (d-pad right)", "The pad's d-pad right: explosives, the partner menu.", ["dpadright", "dpad_right"], [0x27, b'G'], Drives::Button(RIGHT), Right),
    action!(Driving "DriveHandbrake", "Driving: handbrake", "At the wheel: the handbrake (the A button).", ["drivehandbrake", "drive_handbrake"], [0x20], Drives::Button(A), A),
    action!(Driving "DriveHorn", "Driving: horn / nitrous", "At the wheel: the horn, nitrous where there is (the left stick pressed).", ["drivehorn", "drive_horn"], [b'E'], Drives::Button(LEFT_STICK), LeftStick),
    action!(Driving "DriveLookBehind", "Driving: look behind", "At the wheel: look behind (the right stick pressed).", ["drivelookbehind", "drive_look_behind"], [b'C'], Drives::Button(RIGHT_STICK), RightStick),
    action!(Driving "DriveRadio", "Driving: radio", "At the wheel: the radio (d-pad left).", ["driveradio", "drive_radio"], [b'Q'], Drives::Button(LEFT), Left),
    action!(Driving "DriveAim", "Driving: drive-by aim", "At the wheel or an aircraft's controls: aim (the left bumper).", ["driveaim", "drive_aim"], [0x02], Drives::Button(LEFT_SHOULDER), LeftShoulder),
    action!(Cycling "CycleFaster", "Cycling: pedal faster", "On a bicycle: pedal faster (the A button).", ["cyclefaster", "cycle_faster"], [0x10], Drives::Button(A), A),
    action!(Cycling "CycleHop", "Cycling: bunny hop", "On a bicycle: bunny hop (the B button).", ["cyclehop", "cycle_hop"], [0x20], Drives::Button(B), B),
    action!(Driving "DriveLeanForward", "Driving: lean forward", "At the wheel: lean forward (a bike's; a car's in the air).", ["driveleanforward", "drive_lean_forward"], [0xA0], Drives::LeanForward, LeftStickUp),
    action!(Driving "DriveLeanBack", "Driving: lean back", "At the wheel: lean back (a bike's wheelie; a car's in the air).", ["driveleanback", "drive_lean_back"], [0xA2], Drives::LeanBack, LeftStickDown),
    action!(Cycling "CycleLeanForward", "Cycling: stoppie (lean forward)", "On a bicycle: lean forward.", ["cycleleanforward", "cycle_lean_forward"], [0xA4], Drives::LeanForward, LeftStickUp),
    action!(Cycling "CycleLeanBack", "Cycling: wheelie (lean back)", "On a bicycle: lean back.", ["cycleleanback", "cycle_lean_back"], [0xA2], Drives::LeanBack, LeftStickDown),
    action!(Flying "FlyNoseDown", "Flying: nose down", "At an aircraft's controls: push the nose down (W and S are the throttle).", ["flynosedown", "fly_nose_down"], [0xA0, 0x68], Drives::LeanForward, LeftStickUp),
    action!(Flying "FlyNoseUp", "Flying: nose up", "At an aircraft's controls: pull the nose up.", ["flynoseup", "fly_nose_up"], [0xA2, 0x65], Drives::LeanBack, LeftStickDown),
    action!(Menu "MenuPrev", "Menus: previous tab", "In the game's menus and map: the tab to the left (the left bumper).", ["menuprev", "menu_prev"], [b'Q'], Drives::Button(LEFT_SHOULDER), LeftShoulder),
    action!(Menu "MenuNext", "Menus: next tab", "In the game's menus and map: the tab to the right (the right bumper).", ["menunext", "menu_next"], [b'E'], Drives::Button(RIGHT_SHOULDER), RightShoulder),
    action!(Driving "DriveShoot", "Driving: drive-by shoot", "At the wheel or an aircraft's controls: shoot (the right bumper).", ["driveshoot", "drive_shoot"], [0x01], Drives::Button(RIGHT_SHOULDER), RightShoulder),
];

/// Keys that always do what they do, beside the actions' own: `controls.ini` names, keys,
/// and the button.
const FIXED: &[(&[&str], u8, u32)] = &[
    (&["pause"], b'P', MENU),
    (&["confirm"], 0x0D, A),
    (&["cancel"], 0x08, B),
];

struct Bindings {
    // Map of virtual key code -> button bit
    buttons: Vec<(u8, u32)>,
    /// In the driver's seat: these keys press these buttons, and nothing else.
    drive_buttons: Vec<(u8, u32)>,
    /// At an aircraft's controls: these keys press these buttons (drive-by aim and shoot).
    pilot_buttons: Vec<(u8, u32)>,
    /// On a bicycle: these keys press these buttons (the cycling actions, and the driving
    /// ones but the handbrake).
    cycle_buttons: Vec<(u8, u32)>,
    /// In the title's menus: these keys press these buttons.
    menu_buttons: Vec<(u8, u32)>,
    /// The keys of leaning forward and back at the wheel, on a bicycle and at an aircraft's
    /// controls ([`LEAN_DRIVER`], [`LEAN_CYCLIST`], [`LEAN_PILOT`]).
    lean: [(Vec<u8>, Vec<u8>); 3],
    left_trigger: Vec<u8>,
    right_trigger: Vec<u8>,
    move_up: Vec<u8>,
    move_down: Vec<u8>,
    move_left: Vec<u8>,
    move_right: Vec<u8>,
    /// Each of [`ACTIONS`]' keys, in its order.
    actions: Vec<Vec<u8>>,
    /// The file the menu writes: the one read, else one beside larp.exe.
    write_to: Option<std::path::PathBuf>,
}

const LEAN_DRIVER: usize = 0;
const LEAN_CYCLIST: usize = 1;
const LEAN_PILOT: usize = 2;

/// Left and right Shift, Ctrl and Alt as the one key.
fn either_side(vk: u8) -> u8 {
    match vk {
        0xA0 | 0xA1 => 0x10,
        0xA2 | 0xA3 => 0x11,
        0xA4 | 0xA5 => 0x12,
        v => v,
    }
}

fn parse_vk(name: &str) -> Option<u8> {
    let s = name.trim().to_ascii_uppercase();
    if s.len() == 1 {
        let b = s.as_bytes()[0];
        if b.is_ascii_alphanumeric() {
            return Some(b);
        }
    }
    if let Some(hex) = s.strip_prefix("0X") {
        if let Ok(v) = u8::from_str_radix(hex, 16) {
            return Some(v);
        }
    }
    match s.as_str() {
        // Mouse buttons (Darner's names): virtual keys 1, 2, 4, 5 and 6.
        "MOUSE1" | "LMB" | "MOUSELEFT" => Some(0x01),
        "MOUSE2" | "RMB" | "MOUSERIGHT" => Some(0x02),
        "MOUSE3" | "MMB" | "MOUSEMIDDLE" => Some(0x04),
        "MOUSE4" | "XBUTTON1" | "MOUSEX1" => Some(0x05),
        "MOUSE5" | "XBUTTON2" | "MOUSEX2" => Some(0x06),
        "SPACE" | "SPACEBAR" => Some(0x20),
        "SHIFT" => Some(0x10),
        "LSHIFT" | "LEFT_SHIFT" | "LEFTSHIFT" => Some(0xA0),
        "RSHIFT" | "RIGHT_SHIFT" | "RIGHTSHIFT" => Some(0xA1),
        "CTRL" | "CONTROL" => Some(0x11),
        "LCTRL" | "LCONTROL" | "LEFT_CTRL" | "LEFTCTRL" => Some(0xA2),
        "RCTRL" | "RCONTROL" | "RIGHT_CTRL" | "RIGHTCTRL" => Some(0xA3),
        "ALT" | "MENU" => Some(0x12),
        "LALT" | "LMENU" | "LEFT_ALT" | "LEFTALT" => Some(0xA4),
        "RALT" | "RMENU" | "RIGHT_ALT" | "RIGHTALT" => Some(0xA5),
        "TAB" => Some(0x09),
        "ENTER" | "RETURN" => Some(0x0D),
        "ESC" | "ESCAPE" => Some(0x1B),
        "BACKSPACE" | "BACK" => Some(0x08),
        "UP" | "ARROW_UP" => Some(0x26),
        "DOWN" | "ARROW_DOWN" => Some(0x28),
        "LEFT" | "ARROW_LEFT" => Some(0x25),
        "RIGHT" | "ARROW_RIGHT" => Some(0x27),
        "CAPSLOCK" | "CAPS" => Some(0x14),
        "INSERT" | "INS" => Some(0x2D),
        "DELETE" | "DEL" => Some(0x2E),
        "HOME" => Some(0x24),
        "END" => Some(0x23),
        "PAGEUP" | "PGUP" => Some(0x21),
        "PAGEDOWN" | "PGDN" => Some(0x22),
        "F1" => Some(0x70),
        "F2" => Some(0x71),
        "F3" => Some(0x72),
        "F4" => Some(0x73),
        "F5" => Some(0x74),
        "F6" => Some(0x75),
        "F7" => Some(0x76),
        "F8" => Some(0x77),
        "F9" => Some(0x78),
        "F10" => Some(0x79),
        "F11" => Some(0x7A),
        "F12" => Some(0x7B),
        "NUM0" | "NUMPAD0" => Some(0x60),
        "NUM1" | "NUMPAD1" => Some(0x61),
        "NUM2" | "NUMPAD2" => Some(0x62),
        "NUM3" | "NUMPAD3" => Some(0x63),
        "NUM4" | "NUMPAD4" => Some(0x64),
        "NUM5" | "NUMPAD5" => Some(0x65),
        "NUM6" | "NUMPAD6" => Some(0x66),
        "NUM7" | "NUMPAD7" => Some(0x67),
        "NUM8" | "NUMPAD8" => Some(0x68),
        "NUM9" | "NUMPAD9" => Some(0x69),
        "MINUS" | "-" => Some(0xBD),
        "EQUALS" | "PLUS" | "=" => Some(0xBB),
        "COMMA" | "," => Some(0xBC),
        "PERIOD" | "DOT" | "." => Some(0xBE),
        "SLASH" | "/" => Some(0xBF),
        "SEMICOLON" | ";" => Some(0xBA),
        "LBRACKET" | "[" => Some(0xDB),
        "RBRACKET" | "]" => Some(0xDD),
        "BACKSLASH" | "\\" => Some(0xDC),
        "GRAVE" | "TILDE" | "`" => Some(0xC0),
        "QUOTE" | "'" => Some(0xDE),
        _ => None,
    }
}

fn parse_ini_text(text: &str) -> HashMap<String, String> {
    let mut custom = HashMap::new();
    for line in text.trim_start_matches('\u{FEFF}').lines() {
        let t = line.split([';', '#']).next().unwrap_or("").trim();
        if t.is_empty() || t.starts_with('[') {
            continue;
        }
        if let Some((k, v)) = t.split_once('=') {
            let key = k.trim().trim_start_matches('\u{FEFF}').to_ascii_lowercase();
            let val = v.trim().to_owned();
            if !key.is_empty() && !val.is_empty() {
                custom.insert(key, val);
            }
        }
    }
    custom
}

fn key_held(keys: &[KeyState], vk: u8) -> bool {
    // `gameinput::host::keys()` intentionally omits generic VK_SHIFT/CONTROL/MENU
    // (0x10..=0x12) and reports left/right virtual keys (0xA0..=0xA5) instead.
    match vk {
        0x10 => keys.iter().any(|k| matches!(k.virtual_key, 0x10 | 0xA0 | 0xA1)),
        0x11 => keys.iter().any(|k| matches!(k.virtual_key, 0x11 | 0xA2 | 0xA3)),
        0x12 => keys.iter().any(|k| matches!(k.virtual_key, 0x12 | 0xA4 | 0xA5)),
        _ => keys.iter().any(|k| k.virtual_key == vk),
    }
}

static CONFIG: std::sync::RwLock<Option<std::sync::Arc<Bindings>>> = std::sync::RwLock::new(None);

/// The bindings, read from `controls.ini` at the first call and after [`reload_controls`].
fn load_config() -> std::sync::Arc<Bindings> {
    if let Some(b) = CONFIG.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
        return b.clone();
    }
    let built = std::sync::Arc::new(build_config());
    CONFIG.write().unwrap_or_else(|e| e.into_inner()).get_or_insert(built).clone()
}

/// Has the next poll read `controls.ini` again (the menu changed it).
pub fn reload_controls() {
    *CONFIG.write().unwrap_or_else(|e| e.into_inner()) = None;
}

fn build_config() -> Bindings {
        let mut sens = std::env::var("LARP_MOUSE_SENS")
            .or_else(|_| std::env::var("DARNER_MOUSE_SENS"))
            .ok()
            .and_then(|s| s.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite() && *v > 0.05)
            .unwrap_or(1.0);
        let mut invert_y = std::env::var("LARP_MOUSE_INVERT_Y")
            .or_else(|_| std::env::var("DARNER_MOUSE_INVERT_Y"))
            .is_ok_and(|v| v.trim() == "1");
        let mut wheel_inv = std::env::var("LARP_WHEEL_SCROLL_INVERT")
            .or_else(|_| std::env::var("DARNER_WHEEL_SCROLL_INVERT"))
            .is_ok_and(|v| v.trim() == "1");
        let mut auto_center = std::env::var("LARP_VEHICLE_AUTO_CENTER")
            .or_else(|_| std::env::var("DARNER_VEHICLE_AUTO_CENTER"))
            .map_or(true, |v| v.trim() != "0");

        let mut custom: HashMap<String, String> = HashMap::new();
        let mut candidates: Vec<std::path::PathBuf> = Vec::new();
        if let Ok(explicit) = std::env::var("LARP_CONTROLS_INI") {
            let trimmed = explicit.trim();
            if !trimmed.is_empty() {
                candidates.push(std::path::PathBuf::from(trimmed));
            }
        }
        // Where a new file goes: beside larp.exe.
        let mut beside_exe = None;
        if let Ok(exe) = std::env::current_exe() {
            if let Some(root) = exe.parent().and_then(|p| p.parent()) {
                candidates.push(root.join("controls.ini"));
                candidates.push(root.join("data").join("7952987A").join("controls.ini"));
            }
            if let Some(bin) = exe.parent() {
                candidates.push(bin.join("controls.ini"));
                beside_exe = Some(bin.join("controls.ini"));
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            candidates.push(cwd.join("controls.ini"));
        }
        let mut read_from = None;
        for path in candidates {
            if let Ok(text) = std::fs::read_to_string(&path) {
                custom = parse_ini_text(&text);
                tracing::info!(
                    path = %path.display(),
                    entries = custom.len(),
                    "loaded custom controls.ini"
                );
                read_from = Some(path);
                break;
            }
        }
        let write_to = read_from.clone().or(beside_exe);

        if let Some(v) = custom
            .get("sensitivity")
            .or_else(|| custom.get("mouse_sensitivity"))
            .and_then(|s| s.parse::<f32>().ok())
        {
            if v.is_finite() && v >= 0.01 {
                sens = v;
            }
        }
        if let Some(v) = custom.get("invert_y") {
            invert_y = v == "1" || v.eq_ignore_ascii_case("true");
        }
        if let Some(v) = custom.get("wheel_invert") {
            wheel_inv = v == "1" || v.eq_ignore_ascii_case("true");
        }
        if let Some(v) = custom.get("vehicle_auto_center") {
            auto_center = !(v == "0" || v.eq_ignore_ascii_case("false"));
        }

        SENS_BITS.store(sens.to_bits(), Ordering::Relaxed);
        INVERT_Y.store(invert_y, Ordering::Relaxed);
        WHEEL_INVERT.store(wheel_inv, Ordering::Relaxed);
        VEHICLE_AUTO_CENTER.store(auto_center, Ordering::Relaxed);

        // Supports both larp controls.ini names (sprint, jump, enter_vehicle, ...)
        // and Darner bindings.ini names (A, X, Y, B, LB, RB, LS, RS, Menu, View, DpadUp, MoveUp, ...),
        // including comma-separated multi-key binds (e.g. `A = Shift, Enter`).
        let key_for = |names: &[&str], default: &[u8]| -> Vec<u8> {
            for &name in names {
                if let Some(raw) = custom.get(name) {
                    let parsed: Vec<u8> = raw
                        .split(',')
                        .filter_map(|part| parse_vk(part.trim()))
                        .collect();
                    if !parsed.is_empty() {
                        return parsed;
                    }
                }
            }
            default.to_vec()
        };
        let actions: Vec<Vec<u8>> = ACTIONS.iter().map(|a| key_for(a.aliases, a.default)).collect();
        let mut buttons: Vec<(u8, u32)> = Vec::new();
        let mut drive_buttons: Vec<(u8, u32)> = Vec::new();
        let mut pilot_buttons: Vec<(u8, u32)> = Vec::new();
        let mut cycle_buttons: Vec<(u8, u32)> = Vec::new();
        let mut menu_buttons: Vec<(u8, u32)> = Vec::new();
        let mut lean: [(Vec<u8>, Vec<u8>); 3] = Default::default();
        let (mut left_trigger, mut right_trigger) = (Vec::new(), Vec::new());
        let (mut move_up, mut move_down, mut move_left, mut move_right) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for (action, keys) in ACTIONS.iter().zip(&actions) {
            if matches!(action.drives, Drives::LeanForward | Drives::LeanBack) {
                let seat = match action.scope {
                    Scope::Driving => LEAN_DRIVER,
                    Scope::Cycling => LEAN_CYCLIST,
                    _ => LEAN_PILOT,
                };
                if action.drives == Drives::LeanForward {
                    lean[seat].0 = keys.clone();
                } else {
                    lean[seat].1 = keys.clone();
                }
                continue;
            }
            if action.scope != Scope::Always {
                if let Drives::Button(bit) = action.drives {
                    let pressed = keys.iter().map(|&vk| (vk, bit));
                    match action.scope {
                        Scope::Driving => {
                            drive_buttons.extend(pressed.clone());
                            if matches!(action.name, "DriveAim" | "DriveShoot") {
                                pilot_buttons.extend(pressed.clone());
                            }
                            if action.name != "DriveHandbrake" {
                                cycle_buttons.extend(pressed);
                            }
                        }
                        Scope::Cycling => cycle_buttons.extend(pressed),
                        Scope::Menu => menu_buttons.extend(pressed),
                        Scope::Flying | Scope::Always => {}
                    }
                }
                continue;
            }
            match action.drives {
                Drives::Button(bit) => buttons.extend(keys.iter().map(|&vk| (vk, bit))),
                Drives::LeftTrigger => left_trigger = keys.clone(),
                Drives::RightTrigger => right_trigger = keys.clone(),
                Drives::MoveUp => move_up = keys.clone(),
                Drives::MoveDown => move_down = keys.clone(),
                Drives::MoveLeft => move_left = keys.clone(),
                Drives::MoveRight => move_right = keys.clone(),
                Drives::LeanForward | Drives::LeanBack => {}
            }
        }
        for &(names, default, bit) in FIXED {
            buttons.extend(key_for(names, &[default]).into_iter().map(|vk| (vk, bit)));
        }
        buttons.push((b'1', UP));
        buttons.push((b'2', DOWN));
        buttons.push((b'3', LEFT));
        buttons.push((b'4', RIGHT));

        tracing::info!(
            sensitivity = sens,
            invert_y,
            wheel_invert = wheel_inv,
            binds = buttons.len(),
            "mouse & keyboard config ready"
        );

        Bindings {
            buttons,
            drive_buttons,
            pilot_buttons,
            cycle_buttons,
            menu_buttons,
            lean,
            left_trigger,
            right_trigger,
            move_up,
            move_down,
            move_left,
            move_right,
            actions,
            write_to,
        }
}

/// The seats the key-cap prompts are drawn for, in the order of their tables
/// ([`bound_keys_for`], [`seat_index`]).
pub const SEATS: [Seat; 5] = [Seat::OnFoot, Seat::Driver, Seat::Cyclist, Seat::Pilot, Seat::Menu];

/// Where in [`SEATS`] the player sits now.
pub fn seat_index() -> usize {
    let now = seat();
    SEATS.iter().position(|&s| s == now).unwrap_or(0)
}

/// Each pad control's keys on foot (`bound_keys_for(Seat::OnFoot)`).
pub fn bound_keys() -> Vec<(larp_core::pad::PadControl, Vec<u8>)> {
    bound_keys_for(Seat::OnFoot)
}

/// Each pad control's keys from `controls.ini` in `seat` (first choice first), for the
/// key-cap prompts (`larp_game::prompts::use_situation_keys`): the seat's own actions and
/// pedals first, then the actions of everywhere with the keys the seat takes for itself
/// left out, each with the keys that always press its button after. The right stick is
/// the mouse: none.
pub fn bound_keys_for(seat: Seat) -> Vec<(larp_core::pad::PadControl, Vec<u8>)> {
    use larp_core::pad::PadControl as P;
    let cfg = load_config();
    let own = |a: &Action| match seat {
        Seat::Driver => a.scope == Scope::Driving,
        Seat::Cyclist => {
            a.scope == Scope::Cycling
                || (a.scope == Scope::Driving
                    && a.name != "DriveHandbrake"
                    && !matches!(a.drives, Drives::LeanForward | Drives::LeanBack))
        }
        Seat::Pilot => a.scope == Scope::Flying || matches!(a.name, "DriveAim" | "DriveShoot"),
        Seat::Menu => a.scope == Scope::Menu,
        Seat::OnFoot => false,
    };
    let seated = matches!(seat, Seat::Driver | Seat::Cyclist | Seat::Pilot);
    let mut out = Vec::new();
    let mut taken: Vec<u8> = Vec::new();
    for (action, keys) in ACTIONS.iter().zip(&cfg.actions) {
        if own(action) {
            out.push((action.prompt, keys.clone()));
            taken.extend(keys);
        }
    }
    if seated {
        // Forward and back are the triggers (the lean actions are the stick's, above).
        out.push((P::RightTrigger, cfg.move_up.clone()));
        out.push((P::LeftTrigger, cfg.move_down.clone()));
    }
    let is_taken = |vk: u8| taken.iter().any(|&t| either_side(t) == either_side(vk));
    for (action, keys) in ACTIONS.iter().zip(&cfg.actions) {
        // Focus and Camera press two buttons: the prompts of each are their own actions' keys.
        if action.scope != Scope::Always || matches!(action.name, "Focus" | "Camera") {
            continue;
        }
        let mut keys: Vec<u8> = keys.iter().copied().filter(|&vk| !is_taken(vk)).collect();
        let extra: &[u8] = match action.prompt {
            P::A => &[0x0D],
            P::B => &[0x08],
            P::Up => b"1",
            P::Down => b"2",
            P::Left => b"3",
            P::Right => b"4",
            _ => &[],
        };
        for &k in extra {
            if !keys.contains(&k) {
                keys.push(k);
            }
        }
        out.push((action.prompt, keys));
    }
    out
}

/// The keys each of [`ACTIONS`] has now, in its order.
pub fn action_keys() -> Vec<Vec<u8>> {
    load_config().actions.clone()
}

/// The file the menu writes the bindings to.
pub fn controls_file() -> Option<std::path::PathBuf> {
    load_config().write_to.clone()
}

/// Gives action `index` of [`ACTIONS`] the keys `keys` in `controls.ini`, or its default
/// with `None` (its line taken out), and has the next poll use them. The file it wrote.
pub fn set_action_keys(index: usize, keys: Option<&[u8]>) -> Result<std::path::PathBuf, String> {
    let action = ACTIONS.get(index).ok_or("no such action")?;
    let line = keys.filter(|k| !k.is_empty()).map(|keys| {
        let names: Vec<String> = keys.iter().map(|&k| vk_name(k)).collect();
        format!("{} = {}", action.name, names.join(", "))
    });
    let path = rewrite_ini(action.aliases, line)?;
    reload_controls();
    Ok(path)
}

/// Takes every action's line out of `controls.ini`: each has its default keys again.
pub fn reset_all_actions() -> Result<std::path::PathBuf, String> {
    let names: Vec<&str> = ACTIONS.iter().flat_map(|a| a.aliases.iter().copied()).collect();
    let path = rewrite_ini(&names, None)?;
    reload_controls();
    Ok(path)
}

/// Writes `controls.ini` with its lines whose key is one of `keys` (any case) taken out and
/// `line` put where the first of them was (or at the end).
fn rewrite_ini(keys: &[&str], line: Option<String>) -> Result<std::path::PathBuf, String> {
    let path = load_config().write_to.clone().ok_or("no place for controls.ini")?;
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{} not read ({e})", path.display())),
    };
    let ours = |l: &str| {
        let t = l.split([';', '#']).next().unwrap_or("").trim();
        t.split_once('=').is_some_and(|(k, _)| {
            let k = k.trim().trim_start_matches('\u{FEFF}').to_ascii_lowercase();
            keys.contains(&k.as_str())
        })
    };
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let at = lines.iter().position(|l| ours(l));
    lines.retain(|l| !ours(l));
    if let Some(line) = line {
        match at {
            Some(at) => lines.insert(at.min(lines.len()), line),
            None => lines.push(line),
        }
    }
    let mut out = lines.join("\r\n");
    out.push_str("\r\n");
    let new = path.with_extension("ini.new");
    std::fs::write(&new, out)
        .and_then(|()| std::fs::rename(&new, &path))
        .map_err(|e| format!("{} not written ({e})", path.display()))?;
    Ok(path)
}

/// A key's name as `controls.ini` takes it ([`parse_vk`] reads it back).
pub fn vk_name(vk: u8) -> String {
    let named = match vk {
        0x01 => "Mouse1",
        0x02 => "Mouse2",
        0x04 => "Mouse3",
        0x05 => "Mouse4",
        0x06 => "Mouse5",
        0x08 => "Backspace",
        0x09 => "Tab",
        0x0D => "Enter",
        0x10 => "Shift",
        0x11 => "Ctrl",
        0x12 => "Alt",
        0x14 => "CapsLock",
        0x1B => "Esc",
        0x20 => "Space",
        0x21 => "PageUp",
        0x22 => "PageDown",
        0x23 => "End",
        0x24 => "Home",
        0x25 => "Left",
        0x26 => "Up",
        0x27 => "Right",
        0x28 => "Down",
        0x2D => "Insert",
        0x2E => "Delete",
        0xA0 => "LShift",
        0xA1 => "RShift",
        0xA2 => "LCtrl",
        0xA3 => "RCtrl",
        0xA4 => "LAlt",
        0xA5 => "RAlt",
        0xBA => "Semicolon",
        0xBB => "Equals",
        0xBC => "Comma",
        0xBD => "Minus",
        0xBE => "Period",
        0xBF => "Slash",
        0xC0 => "Grave",
        0xDB => "LBracket",
        0xDC => "Backslash",
        0xDD => "RBracket",
        0xDE => "Quote",
        b'0'..=b'9' | b'A'..=b'Z' => return char::from(vk).to_string(),
        0x60..=0x69 => return format!("Num{}", vk - 0x60),
        0x70..=0x7B => return format!("F{}", vk - 0x6F),
        _ => return format!("0x{vk:02X}"),
    };
    named.to_owned()
}

/// A key's name as the menu shows it: short, with arrows and mouse buttons as such.
pub fn vk_label(vk: u8) -> String {
    match vk {
        0x01 => "LMB".to_owned(),
        0x02 => "RMB".to_owned(),
        0x04 => "MMB".to_owned(),
        0x05 => "Mouse 4".to_owned(),
        0x06 => "Mouse 5".to_owned(),
        0x25 => "\u{2190}".to_owned(),
        0x26 => "\u{2191}".to_owned(),
        0x27 => "\u{2192}".to_owned(),
        0x28 => "\u{2193}".to_owned(),
        0x08 => "Bksp".to_owned(),
        0x14 => "Caps".to_owned(),
        0x21 => "PgUp".to_owned(),
        0x22 => "PgDn".to_owned(),
        0x2D => "Ins".to_owned(),
        0x2E => "Del".to_owned(),
        0xBA => ";".to_owned(),
        0xBB => "=".to_owned(),
        0xBC => ",".to_owned(),
        0xBD => "-".to_owned(),
        0xBE => ".".to_owned(),
        0xBF => "/".to_owned(),
        0xC0 => "`".to_owned(),
        0xDB => "[".to_owned(),
        0xDC => "\\".to_owned(),
        0xDD => "]".to_owned(),
        0xDE => "'".to_owned(),
        _ => vk_name(vk),
    }
}

pub fn mouse_captured() -> bool {
    CAPTURED.load(Ordering::Relaxed)
}

#[cfg(windows)]
pub fn register_raw_mouse(hwnd: windows_sys::Win32::Foundation::HWND) {
    use windows_sys::Win32::UI::Input::{RAWINPUTDEVICE, RegisterRawInputDevices};
    if !mnk_enabled() || REGISTERED.swap(true, Ordering::Relaxed) {
        return;
    }
    let _ = load_config();
    let rid = RAWINPUTDEVICE {
        usUsagePage: 0x01, // HID_USAGE_PAGE_GENERIC
        usUsage: 0x02,     // HID_USAGE_GENERIC_MOUSE
        dwFlags: 0,
        hwndTarget: hwnd,
    };
    let ok = unsafe { RegisterRawInputDevices(&rid, 1, size_of::<RAWINPUTDEVICE>() as u32) };
    if ok == 0 {
        tracing::warn!("mouse: RegisterRawInputDevices failed");
    } else {
        tracing::info!("mouse: Raw Input registered for KB+M camera control");
    }
}

#[cfg(windows)]
pub fn set_capture(hwnd: windows_sys::Win32::Foundation::HWND, capture: bool) {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::WindowsAndMessaging::{ClipCursor, GetClientRect, ShowCursor};
    let prev = CAPTURED.swap(capture, Ordering::Relaxed);
    if prev == capture {
        return;
    }
    unsafe {
        if capture {
            let mut rc = RECT::default();
            if GetClientRect(hwnd, &mut rc) != 0 {
                let mut tl = windows_sys::Win32::Foundation::POINT { x: rc.left, y: rc.top };
                let mut br = windows_sys::Win32::Foundation::POINT { x: rc.right, y: rc.bottom };
                ClientToScreen(hwnd, &mut tl);
                ClientToScreen(hwnd, &mut br);
                let clip = RECT { left: tl.x, top: tl.y, right: br.x, bottom: br.y };
                ClipCursor(&clip);
            }
            while ShowCursor(0) >= 0 {}
            tracing::debug!("mouse: captured for camera look");
        } else {
            ClipCursor(std::ptr::null());
            while ShowCursor(1) < 0 {}
            MOUSE_BUTTONS.store(0, Ordering::Relaxed);
            RAW_DX.store(0, Ordering::Relaxed);
            RAW_DY.store(0, Ordering::Relaxed);
            if let Ok(mut f) = LOOK_FILTER.lock() {
                f.vx = 0.0;
                f.vy = 0.0;
                f.last = None;
                f.last_motion = None;
            }
            tracing::debug!("mouse: released");
        }
    }
}

#[cfg(windows)]
pub fn handle_window_message(
    hwnd: windows_sys::Win32::Foundation::HWND,
    message: u32,
    wparam: usize,
    lparam: isize,
) -> bool {
    use windows_sys::Win32::UI::Input::{
        GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTHEADER, RID_INPUT, RIM_TYPEMOUSE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging as wm;

    if !mnk_enabled() {
        return false;
    }
    if !REGISTERED.load(Ordering::Relaxed) {
        register_raw_mouse(hwnd);
    }

    match message {
        wm::WM_KILLFOCUS => {
            set_capture(hwnd, false);
            false
        }
        wm::WM_ACTIVATE => {
            if (wparam & 0xFFFF) == 0 {
                set_capture(hwnd, false);
            }
            false
        }
        wm::WM_LBUTTONDOWN => {
            if !CAPTURED.load(Ordering::Relaxed)
                && (controls_mode() == ControlsMode::Mnk
                    || !super::HOST_PAD_USED.load(Ordering::Relaxed))
            {
                set_capture(hwnd, true);
                return true;
            }
            MOUSE_BUTTONS.fetch_or(MB_LEFT, Ordering::Relaxed);
            false
        }
        wm::WM_LBUTTONUP => {
            MOUSE_BUTTONS.fetch_and(!MB_LEFT, Ordering::Relaxed);
            false
        }
        wm::WM_RBUTTONDOWN => {
            MOUSE_BUTTONS.fetch_or(MB_RIGHT, Ordering::Relaxed);
            false
        }
        wm::WM_RBUTTONUP => {
            MOUSE_BUTTONS.fetch_and(!MB_RIGHT, Ordering::Relaxed);
            false
        }
        wm::WM_MBUTTONDOWN => {
            MOUSE_BUTTONS.fetch_or(MB_MIDDLE, Ordering::Relaxed);
            false
        }
        wm::WM_MBUTTONUP => {
            MOUSE_BUTTONS.fetch_and(!MB_MIDDLE, Ordering::Relaxed);
            false
        }
        wm::WM_XBUTTONDOWN => {
            let hi = (wparam >> 16) as u16;
            if hi == 1 {
                MOUSE_BUTTONS.fetch_or(MB_X1, Ordering::Relaxed);
            } else if hi == 2 {
                MOUSE_BUTTONS.fetch_or(MB_X2, Ordering::Relaxed);
            }
            false
        }
        wm::WM_XBUTTONUP => {
            let hi = (wparam >> 16) as u16;
            if hi == 1 {
                MOUSE_BUTTONS.fetch_and(!MB_X1, Ordering::Relaxed);
            } else if hi == 2 {
                MOUSE_BUTTONS.fetch_and(!MB_X2, Ordering::Relaxed);
            }
            false
        }
        wm::WM_MOUSEWHEEL => {
            if CAPTURED.load(Ordering::Relaxed) {
                let delta = ((wparam >> 16) as u16) as i16;
                let signed = if WHEEL_INVERT.load(Ordering::Relaxed) {
                    -i32::from(delta)
                } else {
                    i32::from(delta)
                };
                WHEEL_ACCUM.fetch_add(signed, Ordering::Relaxed);
            }
            false
        }
        wm::WM_KEYDOWN => {
            // Alt+M or F10 releases mouse capture cleanly
            if wparam == 0x79 /* VK_F10 */ {
                set_capture(hwnd, false);
            }
            false
        }
        wm::WM_INPUT => {
            if !CAPTURED.load(Ordering::Relaxed) {
                return false;
            }
            let mut raw = std::mem::MaybeUninit::<RAWINPUT>::zeroed();
            let mut size = size_of::<RAWINPUT>() as u32;
            let got = unsafe {
                GetRawInputData(
                    lparam as HRAWINPUT,
                    RID_INPUT,
                    raw.as_mut_ptr().cast(),
                    &mut size,
                    size_of::<RAWINPUTHEADER>() as u32,
                )
            };
            if got != u32::MAX {
                let raw = unsafe { raw.assume_init() };
                if raw.header.dwType == RIM_TYPEMOUSE as u32 {
                    let m = unsafe { raw.data.mouse };
                    if (m.usFlags & 1) == 0 {
                        // Relative motion
                        RAW_DX.fetch_add(m.lLastX, Ordering::Relaxed);
                        RAW_DY.fetch_add(m.lLastY, Ordering::Relaxed);
                    }
                }
            }
            false
        }
        _ => false,
    }
}

struct LookFilter {
    vx: f32,
    vy: f32,
    last: Option<Instant>,
    last_motion: Option<Instant>,
}

static LOOK_FILTER: Mutex<LookFilter> = Mutex::new(LookFilter {
    vx: 0.0,
    vy: 0.0,
    last: None,
    last_motion: None,
});

/// Converts raw mouse counts into a responsive right-stick vector using Darner's
/// velocity-filtered radial deadzone-clear curve (`0.24 + 0.76 * len.min(1.0)`).
/// Clearing the game's ~0.24 right-stick deadzone radially preserves exact aim
/// direction while keeping slow and fast mouse sweeps responsive (Issues #11, #30).
fn smooth_mouse_stick(dx: f32, dy: f32, sens: f32, invert_y: bool) -> (f32, f32) {
    let now = Instant::now();
    let (vx, vy) = {
        let mut f = LOOK_FILTER.lock().unwrap_or_else(|e| e.into_inner());
        let dt = f
            .last
            .replace(now)
            .map(|t| now.duration_since(t).as_secs_f32())
            .unwrap_or(0.004)
            .clamp(0.001, 0.05);
        if dx != 0.0 || dy != 0.0 {
            f.last_motion = Some(now);
        }
        if f.last_motion
            .is_none_or(|t| now.duration_since(t).as_millis() >= 40)
        {
            f.vx = 0.0;
            f.vy = 0.0;
            return (0.0, 0.0);
        }
        // Exponential smoothing (~20 ms tau, matching Darner's mnk.rs)
        let weight = 1.0 - (-dt / 0.020).exp();
        // Scale so `sensitivity = 1.0` maps ~800 counts/sec to full stick deflection
        // (responsive PC-like feel; scales linearly with `sensitivity` in controls.ini).
        let scale = sens * 0.00125 / dt;
        let y_sign = if invert_y { 1.0 } else { -1.0 };
        let target_x = dx * scale;
        let target_y = dy * y_sign * scale;
        f.vx += weight * (target_x - f.vx);
        f.vy += weight * (target_y - f.vy);
        (f.vx, f.vy)
    };

    let length = vx.hypot(vy);
    if length <= 0.001 {
        return (0.0, 0.0);
    }
    // Darner radial deadzone clear (0.24 floor, linear to 1.0) preserving exact angle.
    let gain = (0.24 + 0.76 * length.min(1.0)) / length;
    ((vx * gain).clamp(-1.0, 1.0), (vy * gain).clamp(-1.0, 1.0))
}

/// Builds a `PadState` from PC Mouse & Keyboard when `LARP_CONTROLS=mnk` or mouse is captured.
pub(super) fn mnk_pad(keys: &[KeyState]) -> PadState {
    let cfg = load_config();
    let mb = if CAPTURED.load(Ordering::Relaxed) {
        MOUSE_BUTTONS.load(Ordering::Relaxed)
    } else {
        0
    };
    // Mouse buttons are bound as keys 1, 2, 4, 5 and 6.
    let held = |vk: u8| -> bool {
        match vk {
            0x01 => mb & MB_LEFT != 0,
            0x02 => mb & MB_RIGHT != 0,
            0x04 => mb & MB_MIDDLE != 0,
            0x05 => mb & MB_X1 != 0,
            0x06 => mb & MB_X2 != 0,
            _ => key_held(keys, vk),
        }
    };
    let on = |vk: u8| -> f32 { if held(vk) { 1.0 } else { 0.0 } };
    let any = |vks: &[u8]| -> f32 { if vks.iter().any(|&vk| held(vk)) { 1.0 } else { 0.0 } };

    // At the wheel: forward accelerates (RT) and back brakes and reverses (LT); left Shift
    // and left Ctrl lean forward and back (a bike's, a car's in the air) and press nothing
    // else, as Darner has them; the mouse's buttons aim and shoot (the bumpers), as Darner's
    // driver has them. At an aircraft's controls: forward and back are the throttle (the
    // triggers), left Shift and left Ctrl push the nose down and pull it up (the numpad's 8
    // and 5 too), and the mouse's buttons are the bumpers as at the wheel.
    // On a bicycle: as at the wheel, but Shift pedals faster and Space hops (the cycling
    // actions), and left Ctrl and left Alt lean back (a wheelie) and forward (a stoppie).
    // In the title's menus the menu actions' keys (Q and E: the tabs) do only that.
    let seat = seat();
    let (driving, cycling, flying) = (seat == Seat::Driver, seat == Seat::Cyclist, seat == Seat::Pilot);
    let seated = driving || cycling || flying;
    let special: &[(u8, u32)] = match seat {
        Seat::Driver => &cfg.drive_buttons,
        Seat::Cyclist => &cfg.cycle_buttons,
        Seat::Pilot => &cfg.pilot_buttons,
        Seat::Menu => &cfg.menu_buttons,
        Seat::OnFoot => &[],
    };
    let empty = (Vec::new(), Vec::new());
    let (lean_forward, lean_back) = match seat {
        Seat::Driver => &cfg.lean[LEAN_DRIVER],
        Seat::Cyclist => &cfg.lean[LEAN_CYCLIST],
        Seat::Pilot => &cfg.lean[LEAN_PILOT],
        _ => &empty,
    };
    // A key the seat leans with presses nothing else there, on either side (left Shift
    // leaning, a binding to Shift does not sprint).
    let leans = |vk: u8| lean_forward.iter().chain(lean_back).any(|&l| either_side(l) == either_side(vk));
    let seat_key = |vk: u8| special.iter().any(|&(d, _)| d == vk) || leans(vk);
    let mut buttons = cfg
        .buttons
        .iter()
        .filter(|(vk, _)| !seat_key(*vk) && held(*vk))
        .fold(0u32, |all, (_, bit)| all | bit);
    buttons = special.iter().filter(|(vk, _)| held(*vk)).fold(buttons, |all, (_, bit)| all | bit);

    let wheel = WHEEL_ACCUM.swap(0, Ordering::Relaxed);
    if wheel > 0 {
        buttons |= LEFT;
    } else if wheel < 0 {
        buttons |= RIGHT;
    }

    let (forward, back) = (any(&cfg.move_up), any(&cfg.move_down));
    // Seated, a trigger's keys that press a button there (the mouse's) do not also pull it.
    let pulled = |vks: &[u8]| -> f32 { if vks.iter().any(|&vk| !seat_key(vk) && held(vk)) { 1.0 } else { 0.0 } };
    let left_trigger = if seated { pulled(&cfg.left_trigger).max(back) } else { any(&cfg.left_trigger) };
    let right_trigger = if seated { pulled(&cfg.right_trigger).max(forward) } else { any(&cfg.right_trigger) };

    let dx = RAW_DX.swap(0, Ordering::Relaxed) as f32;
    let dy = RAW_DY.swap(0, Ordering::Relaxed) as f32;
    let sens = f32::from_bits(SENS_BITS.load(Ordering::Relaxed)).max(0.01);
    let (mut rx, mut ry) = smooth_mouse_stick(dx, dy, sens, INVERT_Y.load(Ordering::Relaxed));

    // If vehicle auto-center is disabled, keep tiny deadzone-breaking nudge only when moving
    if !VEHICLE_AUTO_CENTER.load(Ordering::Relaxed) && rx.abs() < 0.02 && ry.abs() < 0.02 {
        // Leave stick neutral
    }

    // Keyboard arrow-style fallback for right stick (I/J/K/L) if mouse isn't moving
    if rx == 0.0 {
        rx = on(b'L') - on(b'J');
    }
    if ry == 0.0 {
        ry = on(b'I') - on(b'K');
    }

    PadState {
        buttons,
        left_trigger,
        right_trigger,
        left_x: any(&cfg.move_right) - any(&cfg.move_left),
        left_y: if seated { any(lean_forward) - any(lean_back) } else { forward - back },
        right_x: rx,
        right_y: ry,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ks(vk: u8) -> KeyState {
        KeyState {
            virtual_key: vk,
            ..Default::default()
        }
    }

    #[test]
    fn ini_parses_with_utf8_bom_comments_and_sections() {
        let raw = "\u{FEFF}sensitivity = 2.5 ; fast\r\n[Controls]\r\njump = E # remap jump\r\nsprint = LSHIFT\r\n";
        let map = parse_ini_text(raw);
        assert_eq!(map.get("sensitivity").map(String::as_str), Some("2.5"));
        assert_eq!(map.get("jump").map(String::as_str), Some("E"));
        assert_eq!(map.get("sprint").map(String::as_str), Some("LSHIFT"));
    }

    #[test]
    fn modifier_vks_match_left_and_right_host_keys() {
        // Host reports VK_LSHIFT (0xA0), VK_RCONTROL (0xA3), VK_LMENU (0xA4)
        let keys = [ks(0xA0), ks(0xA3), ks(0xA4)];
        assert!(key_held(&keys, 0x10), "generic SHIFT must match VK_LSHIFT");
        assert!(key_held(&keys, 0xA0), "explicit LSHIFT must match VK_LSHIFT");
        assert!(!key_held(&keys, 0xA1), "explicit RSHIFT must not match VK_LSHIFT");
        assert!(key_held(&keys, 0x11), "generic CTRL must match VK_RCONTROL");
        assert!(key_held(&keys, 0x12), "generic ALT must match VK_LMENU");
    }

    #[test]
    fn parse_vk_supports_extended_keys() {
        assert_eq!(parse_vk("SHIFT"), Some(0x10));
        assert_eq!(parse_vk("LSHIFT"), Some(0xA0));
        assert_eq!(parse_vk("RCTRL"), Some(0xA3));
        assert_eq!(parse_vk("F5"), Some(0x74));
        assert_eq!(parse_vk("NUM0"), Some(0x60));
        assert_eq!(parse_vk("0x45"), Some(0x45));
    }
}
