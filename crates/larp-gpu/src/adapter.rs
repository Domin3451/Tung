//! The graphics card the host device is made on.
//!
//! `D3D12CreateDevice` without an adapter takes DXGI's first one. On a
//! machine with an integrated and a dedicated GPU that is often the
//! integrated one (the one the screen is wired to), so the title ran on it
//! while the dedicated card stayed idle (#617, #426).
//!
//! The card is now picked here, once, and the device and Streamline use it:
//! - `LARP_ADAPTER=<index|name>` picks one card: its number in the list the
//!   log prints at start (`host adapters:`), or a part of its name
//!   (`LARP_ADAPTER=RTX`, any case).
//! - A per-app choice in Windows (Settings > Display > Graphics) for
//!   `larp.exe` is followed: DXGI's first card is then the one Windows
//!   chose, as before.
//! - With one hardware card, nothing changes: DXGI's first card.
//! - With several, the first of DXGI's high-performance order.
//!
//! Under Wine, nothing changes: the translation layer below picks the card.

use std::sync::OnceLock;

use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::Interface;

/// A card as DXGI lists it (`EnumAdapters1` order).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Listed {
    pub(crate) name: String,
    pub(crate) vendor: u32,
    /// Dedicated video memory in bytes.
    pub(crate) dedicated: u64,
    /// The software rasterizer (or a remote adapter): never picked.
    pub(crate) software: bool,
}

/// Where the device is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pick {
    /// DXGI's first card, as `D3D12CreateDevice` without an adapter takes it.
    Default,
    /// The card at this place of the listed ones.
    Listed(usize),
}

/// Why a card was picked, for the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Why {
    /// `LARP_ADAPTER` named it.
    Asked,
    /// Windows has a per-app graphics preference for this program.
    WindowsPreference,
    /// Not more than one hardware card.
    OnlyOne,
    /// The first hardware card of DXGI's high-performance order.
    HighPerformance,
    /// DXGI gave no high-performance order (no `IDXGIFactory6`).
    NoOrder,
}

/// The card `asked` names (`LARP_ADAPTER`): its place in `listed`, or the
/// first hardware card whose name holds it (any case). `None` when it names
/// none, or a software adapter.
pub(crate) fn asked_card(listed: &[Listed], asked: &str) -> Option<usize> {
    let asked = asked.trim();
    if asked.is_empty() {
        return None;
    }
    if let Ok(at) = asked.parse::<usize>() {
        return listed.get(at).filter(|card| !card.software).map(|_| at);
    }
    let asked = asked.to_lowercase();
    listed
        .iter()
        .position(|card| !card.software && card.name.to_lowercase().contains(&asked))
}

/// The card picked without `LARP_ADAPTER`. `high_performance_first` is
/// DXGI's high-performance order as places in `listed` (empty without one).
pub(crate) fn automatic(
    listed: &[Listed],
    high_performance_first: &[usize],
    windows_preference: bool,
) -> (Pick, Why) {
    if windows_preference {
        return (Pick::Default, Why::WindowsPreference);
    }
    if listed.iter().filter(|card| !card.software).count() <= 1 {
        return (Pick::Default, Why::OnlyOne);
    }
    let first = high_performance_first
        .iter()
        .copied()
        .find(|&at| listed.get(at).is_some_and(|card| !card.software));
    match first {
        // DXGI's first card is what no adapter gives too.
        Some(0) => (Pick::Default, Why::HighPerformance),
        Some(at) => (Pick::Listed(at), Why::HighPerformance),
        None => (Pick::Default, Why::NoOrder),
    }
}

/// Whether a `UserGpuPreferences` value (`GpuPreference=2;...`) holds a
/// choice: 1 (power saving) or 2 (high performance); 0 lets Windows decide.
pub(crate) fn names_a_preference(value: &str) -> bool {
    value.split(';').any(|item| {
        item.split_once('=').is_some_and(|(key, choice)| {
            key.trim().eq_ignore_ascii_case("GpuPreference") && matches!(choice.trim(), "1" | "2")
        })
    })
}

/// The picked card's LUID; `None`: DXGI's first card (no adapter given).
/// Decided once, on first use.
pub(crate) fn chosen() -> Option<LUID> {
    static CHOSEN: OnceLock<Option<LUID>> = OnceLock::new();
    *CHOSEN.get_or_init(choose)
}

/// The picked card, for `D3D12CreateDevice`; `None`: no adapter given.
pub(crate) fn chosen_adapter() -> Option<IDXGIAdapter1> {
    let luid = chosen()?;
    // SAFETY: plain factory and adapter queries.
    unsafe {
        CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))
            .and_then(|factory| factory.EnumAdapterByLuid::<IDXGIAdapter1>(luid))
            .inspect_err(|e| {
                tracing::warn!(error = %e, "host adapter: picked card gone; DXGI's first used");
            })
            .ok()
    }
}

/// The card the device is made on (`chosen`), else DXGI's first: its name
/// and LUID.
pub(crate) fn device_card() -> Option<(String, LUID)> {
    // SAFETY: plain factory and adapter queries.
    let adapter = match chosen_adapter() {
        Some(adapter) => adapter,
        None => unsafe {
            CreateDXGIFactory1::<IDXGIFactory1>()
                .ok()?
                .EnumAdapters1(0)
                .ok()?
        },
    };
    // SAFETY: a descriptor of value fields.
    let desc = unsafe { adapter.GetDesc1() }.ok()?;
    Some((name_of(&desc), desc.AdapterLuid))
}

pub(crate) fn name_of(desc: &DXGI_ADAPTER_DESC1) -> String {
    let len = desc
        .Description
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(desc.Description.len());
    String::from_utf16_lossy(&desc.Description[..len])
}

fn listed_of(desc: &DXGI_ADAPTER_DESC1) -> Listed {
    let flags = (DXGI_ADAPTER_FLAG_SOFTWARE.0 | DXGI_ADAPTER_FLAG_REMOTE.0) as u32;
    Listed {
        name: name_of(desc),
        vendor: desc.VendorId,
        dedicated: desc.DedicatedVideoMemory as u64,
        // The Basic Render Driver, also when not flagged.
        software: desc.Flags & flags != 0 || (desc.VendorId == 0x1414 && desc.DeviceId == 0x8c),
    }
}

fn same(a: LUID, b: LUID) -> bool {
    a.LowPart == b.LowPart && a.HighPart == b.HighPart
}

fn choose() -> Option<LUID> {
    if crate::host::on_wine() {
        return None;
    }
    // SAFETY: plain factory and adapter queries.
    let (listed, luids, order) = unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut listed = Vec::new();
        let mut luids = Vec::new();
        while let Ok(adapter) = factory.EnumAdapters1(listed.len() as u32) {
            let Ok(desc) = adapter.GetDesc1() else { break };
            listed.push(listed_of(&desc));
            luids.push(desc.AdapterLuid);
        }
        let mut order = Vec::new();
        if let Ok(factory) = factory.cast::<IDXGIFactory6>() {
            let mut at = 0;
            while let Ok(adapter) = factory.EnumAdapterByGpuPreference::<IDXGIAdapter1>(
                at,
                DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
            ) {
                at += 1;
                let Ok(desc) = adapter.GetDesc1() else { break };
                if let Some(place) = luids.iter().position(|&l| same(l, desc.AdapterLuid)) {
                    order.push(place);
                }
            }
        }
        (listed, luids, order)
    };
    for (at, card) in listed.iter().enumerate() {
        tracing::info!(
            at,
            name = %card.name,
            vendor = format_args!("{:#06x}", card.vendor),
            dedicated_mb = card.dedicated >> 20,
            software = card.software,
            "host adapters: listed"
        );
    }
    let asked = std::env::var("LARP_ADAPTER")
        .ok()
        .filter(|v| !v.trim().is_empty());
    let mut pick = None;
    if let Some(asked) = &asked {
        match asked_card(&listed, asked) {
            Some(at) => pick = Some((Pick::Listed(at), Why::Asked)),
            None => tracing::warn!(
                asked = %asked,
                "host adapter: LARP_ADAPTER names no hardware card listed; picked as without it"
            ),
        }
    }
    let (pick, why) = pick.unwrap_or_else(|| automatic(&listed, &order, windows_preference()));
    let at = match pick {
        Pick::Default => 0,
        Pick::Listed(at) => at,
    };
    if let Some(card) = listed.get(at) {
        tracing::info!(
            at,
            name = %card.name,
            vendor = format_args!("{:#06x}", card.vendor),
            dedicated_mb = card.dedicated >> 20,
            why = ?why,
            "host adapter: the device is made on this card (LARP_ADAPTER picks another)"
        );
    }
    match pick {
        Pick::Default => None,
        Pick::Listed(at) => luids.get(at).copied(),
    }
}

/// Whether Windows has a per-app graphics preference for this program
/// (`HKCU\Software\Microsoft\DirectX\UserGpuPreferences`, by its path).
fn windows_preference() -> bool {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let wide = |s: &std::ffi::OsStr| -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        s.encode_wide().chain(std::iter::once(0)).collect()
    };
    let key = wide(std::ffi::OsStr::new(
        r"Software\Microsoft\DirectX\UserGpuPreferences",
    ));
    let value = wide(exe.as_os_str());
    let mut buffer = vec![0u16; 512];
    let mut bytes = (buffer.len() * 2) as u32;
    // SAFETY: terminated strings and a buffer of `bytes` bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if status != 0 {
        return false;
    }
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    let text = String::from_utf16_lossy(&buffer[..len]);
    let named = names_a_preference(&text);
    if named {
        tracing::info!(preference = %text, "host adapter: Windows' preference followed");
    }
    named
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(name: &str, vendor: u32, dedicated_mb: u64) -> Listed {
        Listed {
            name: name.to_owned(),
            vendor,
            dedicated: dedicated_mb << 20,
            software: false,
        }
    }

    fn basic_render() -> Listed {
        Listed {
            software: true,
            ..card("Microsoft Basic Render Driver", 0x1414, 0)
        }
    }

    /// #617 / #426: the integrated card is DXGI's first, the dedicated one
    /// first in the high-performance order.
    fn hybrid() -> Vec<Listed> {
        vec![
            card("AMD Radeon(TM) 780M", 0x1002, 512),
            card("NVIDIA GeForce RTX 4070 Ti", 0x10de, 12282),
            basic_render(),
        ]
    }

    #[test]
    fn hybrid_machine_gets_the_high_performance_card() {
        assert_eq!(
            automatic(&hybrid(), &[1, 0, 2], false),
            (Pick::Listed(1), Why::HighPerformance)
        );
    }

    #[test]
    fn windows_per_app_preference_is_followed() {
        assert_eq!(
            automatic(&hybrid(), &[1, 0, 2], true),
            (Pick::Default, Why::WindowsPreference)
        );
    }

    #[test]
    fn one_hardware_card_keeps_the_default() {
        let one = vec![
            card("NVIDIA GeForce RTX 3060", 0x10de, 12288),
            basic_render(),
        ];
        assert_eq!(
            automatic(&one, &[0, 1], false),
            (Pick::Default, Why::OnlyOne)
        );
        assert_eq!(automatic(&[], &[], false), (Pick::Default, Why::OnlyOne));
    }

    #[test]
    fn first_card_already_high_performance_keeps_the_default() {
        let listed = vec![
            card("RTX 4090", 0x10de, 24564),
            card("Intel UHD 770", 0x8086, 128),
        ];
        assert_eq!(
            automatic(&listed, &[0, 1], false),
            (Pick::Default, Why::HighPerformance)
        );
    }

    #[test]
    fn software_adapter_is_never_picked() {
        // An order that puts the software rasterizer first (it never does).
        assert_eq!(
            automatic(&hybrid(), &[2, 1, 0], false),
            (Pick::Listed(1), Why::HighPerformance)
        );
        assert_eq!(asked_card(&hybrid(), "2"), None);
        assert_eq!(asked_card(&hybrid(), "basic render"), None);
    }

    #[test]
    fn no_high_performance_order_keeps_the_default() {
        assert_eq!(
            automatic(&hybrid(), &[], false),
            (Pick::Default, Why::NoOrder)
        );
    }

    #[test]
    fn larp_adapter_by_index_or_name() {
        let listed = hybrid();
        assert_eq!(asked_card(&listed, "0"), Some(0));
        assert_eq!(asked_card(&listed, " 1 "), Some(1));
        assert_eq!(asked_card(&listed, "rtx"), Some(1));
        assert_eq!(asked_card(&listed, "Radeon"), Some(0));
        assert_eq!(asked_card(&listed, "7"), None);
        assert_eq!(asked_card(&listed, "Arc"), None);
        assert_eq!(asked_card(&listed, "  "), None);
    }

    #[test]
    fn user_gpu_preferences_values() {
        assert!(names_a_preference("GpuPreference=2;"));
        assert!(names_a_preference(
            "SwapEffectUpgradeEnable=1;GpuPreference=1;"
        ));
        assert!(!names_a_preference("GpuPreference=0;"));
        assert!(!names_a_preference("SwapEffectUpgradeEnable=1;"));
        assert!(!names_a_preference(""));
    }
}
