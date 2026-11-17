// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! What the graphics card can do, for the cleanup recommendation and for
//! picking which llama.cpp build to download. The core sees memory on its
//! own; the GPU comes from DXGI here, as HardwareInfo expects of the shell.

/// The graphics card with the most dedicated memory: (GB, name).
pub fn gpu() -> Option<(f64, String)> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE};
    unsafe {
        let factory = CreateDXGIFactory1::<IDXGIFactory1>().ok()?;
        let mut best: Option<(u64, String)> = None;
        let mut i = 0;
        while let Ok(adapter) = factory.EnumAdapters1(i) {
            i += 1;
            let Ok(desc) = adapter.GetDesc1() else { continue };
            // The Basic Render Driver, which is the CPU.
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            let memory = desc.DedicatedVideoMemory as u64;
            let name = String::from_utf16_lossy(&desc.Description).trim_end_matches('\0').to_string();
            if best.as_ref().is_none_or(|(m, _)| memory > *m) {
                best = Some((memory, name));
            }
        }
        best.filter(|(memory, _)| *memory > 0).map(|(memory, name)| (memory as f64 / 1_073_741_824.0, name))
    }
}

/// Whether the Vulkan loader is installed. Every current NVIDIA, AMD and
/// Intel driver puts vulkan-1.dll in System32; without it llama.cpp's
/// Vulkan build can only use the CPU.
pub fn vulkan_loader() -> bool {
    use windows::core::w;
    use windows::Win32::Foundation::FreeLibrary;
    use windows::Win32::System::LibraryLoader::{LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
    unsafe {
        match LoadLibraryExW(w!("vulkan-1.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) {
            Ok(module) => {
                let _ = FreeLibrary(module);
                true
            }
            Err(_) => false,
        }
    }
}

/// A GPU llama.cpp can run the cleanup model on through Vulkan.
pub fn vulkan_gpu() -> bool {
    gpu().is_some() && vulkan_loader()
}
