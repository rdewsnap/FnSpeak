//! What the window reads and writes besides settings: history, vocabulary
//! and snippets straight from their databases (the same files the tray's
//! engine uses; SQLite lets both have them open), file dialogs, and the
//! odd question for Windows.

use crate::paths;
use fnspeak_core::history::{Entry, History, Stats};
use fnspeak_core::snippets::{Snippet, SnippetStore};
use fnspeak_core::vocab::{Source, Term, VocabIndex, WordPacks};
use std::collections::BTreeMap;
use std::path::PathBuf;

pub struct Data {
    history: Option<History>,
    vocab: Option<VocabIndex>,
    snippets: Option<SnippetStore>,
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

impl Data {
    pub fn open() -> Data {
        let dir = paths::data_dir();
        let _ = std::fs::create_dir_all(&dir);
        let log = |what: &str, e: &dyn std::fmt::Display| log::error!("Couldn't open {what}: {e}");
        Data {
            history: History::open(dir.join("history.db")).map_err(|e| log("history", &e)).ok(),
            vocab: VocabIndex::open(dir.join("vocabulary.db")).map_err(|e| log("the vocabulary", &e)).ok(),
            snippets: SnippetStore::open(dir.join("snippets.db")).map_err(|e| log("snippets", &e)).ok(),
        }
    }

    pub fn history(&self, query: &str, limit: usize) -> Vec<Entry> {
        self.history.as_ref().and_then(|h| h.search(query.trim(), limit).ok()).unwrap_or_default()
    }

    pub fn stats(&self, recent_days: i64) -> Option<Stats> {
        self.history.as_ref().and_then(|h| h.stats(now() - recent_days * 86_400).ok())
    }

    pub fn delete_entry(&self, id: i64) {
        if let Some(h) = &self.history {
            let _ = h.delete(id);
        }
    }

    /// Delete history older than `days`; 0 deletes everything.
    pub fn purge_history(&self, days: u32) -> Option<usize> {
        let h = self.history.as_ref()?;
        if days == 0 {
            h.clear().ok()
        } else {
            h.purge_older_than(now(), days).ok()
        }
    }

    pub fn terms(&self) -> Vec<Term> {
        self.vocab.as_ref().and_then(|v| v.terms(None).ok()).unwrap_or_default()
    }

    pub fn add_terms(&mut self, terms: &[String]) -> usize {
        self.vocab.as_mut().and_then(|v| v.add_terms(Source::User, terms).ok()).unwrap_or(0)
    }

    pub fn replace_projects(&mut self, terms: Vec<String>) -> usize {
        self.vocab.as_mut().and_then(|v| v.replace_source(Source::Project, terms).ok()).unwrap_or(0)
    }

    pub fn remove_term(&mut self, term: &str) {
        if let Some(v) = &mut self.vocab {
            let _ = v.remove_term(term);
        }
    }

    pub fn snippets(&self) -> Vec<Snippet> {
        self.snippets.as_ref().and_then(|s| s.list().ok()).unwrap_or_default()
    }

    pub fn snippets_available(&self) -> bool {
        self.snippets.is_some()
    }

    /// Add a snippet, or change the one with `id`. The problem to show, or None when saved.
    pub fn save_snippet(&mut self, id: Option<&str>, trigger: &str, text: &str) -> Option<String> {
        let store = self.snippets.as_mut()?;
        let result = match id {
            Some(id) => store.update(id, trigger, text).map(|_| ()),
            None => store.add(trigger, text).map(|_| ()),
        };
        result.err().map(|e| e.to_string())
    }

    pub fn remove_snippet(&mut self, id: &str) {
        if let Some(s) = &mut self.snippets {
            let _ = s.remove(id);
        }
    }

    pub fn snippet_problem(&self, trigger: &str, ignoring: Option<&str>) -> Option<String> {
        self.snippets.as_ref()?.validate_trigger(trigger, ignoring).err().map(|e| e.to_string())
    }
}

/// The word packs and whether each is on, given the user's choices.
pub struct PackInfo {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub entries: usize,
    pub enabled: bool,
}

pub fn word_packs(choices: &BTreeMap<String, bool>) -> Vec<PackInfo> {
    let Some(dir) = paths::word_packs_dir() else { return vec![] };
    let Ok(mut packs) = WordPacks::load_dir(&dir, "windows") else { return vec![] };
    for (id, on) in choices {
        packs.set_enabled(id, *on);
    }
    packs
        .packs()
        .iter()
        .map(|p| PackInfo { id: p.id.clone(), title: p.title.clone(), summary: p.description.clone(), entries: p.entries.len(), enabled: packs.is_enabled(&p.id) })
        .collect()
}

/// Whether Windows lets desktop apps use the microphone (Settings →
/// Privacy & security → Microphone).
pub fn microphone_allowed() -> bool {
    use windows::core::w;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    let read = |root, path| -> Option<String> {
        let mut buf = [0u16; 64];
        let mut size = (buf.len() * 2) as u32;
        unsafe { RegGetValueW(root, path, w!("Value"), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut size)) }.ok().ok()?;
        Some(String::from_utf16_lossy(&buf[..(size as usize / 2).saturating_sub(1)]))
    };
    let base = w!("Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore\\microphone");
    let desktop = w!("Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore\\microphone\\NonPackaged");
    for (root, path) in [(HKEY_LOCAL_MACHINE, base), (HKEY_CURRENT_USER, base), (HKEY_CURRENT_USER, desktop)] {
        if read(root, path).as_deref() == Some("Deny") {
            return false;
        }
    }
    true
}

pub fn open_url(url: &str) {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    unsafe {
        ShellExecuteW(None, windows::core::w!("open"), &windows::core::HSTRING::from(url), None, None, SW_SHOWNORMAL);
    }
}

pub fn open_folder(path: &std::path::Path) {
    let _ = std::fs::create_dir_all(path);
    open_url(&path.display().to_string());
}

/// Apps with a window open now, for "Add app…": (exe name, friendly name).
pub fn running_apps() -> Vec<(String, String)> {
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::core::BOOL;
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, IsWindowVisible};
    unsafe extern "system" fn each(hwnd: HWND, list: LPARAM) -> BOOL {
        let list = &mut *(list.0 as *mut Vec<HWND>);
        if IsWindowVisible(hwnd).as_bool() && !crate::win::window_text(hwnd).is_empty() {
            list.push(hwnd);
        }
        BOOL(1)
    }
    let mut windows: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut windows as *mut _ as isize));
    }
    let mut apps: BTreeMap<String, String> = BTreeMap::new();
    for hwnd in windows {
        let pid = crate::win::window_pid(hwnd);
        if pid == std::process::id() {
            continue;
        }
        let Some(path) = crate::win::process_path(pid) else { continue };
        let exe = std::path::Path::new(&path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if exe.is_empty() || exe.eq_ignore_ascii_case("explorer.exe") || exe.eq_ignore_ascii_case("ApplicationFrameHost.exe") || exe.eq_ignore_ascii_case("TextInputHost.exe") {
            continue;
        }
        let name = crate::context::friendly_name(&path, &exe);
        apps.entry(exe.to_lowercase()).or_insert(name);
    }
    let mut list: Vec<(String, String)> = apps.into_iter().collect();
    list.sort_by_key(|a| a.1.to_lowercase());
    list
}

/// The friendly name for an exe someone added earlier, if it's running;
/// otherwise the exe name itself.
pub fn app_label(exe: &str, running: &[(String, String)]) -> String {
    running.iter().find(|(e, _)| e.eq_ignore_ascii_case(exe)).map(|(_, n)| format!("{n} ({exe})")).unwrap_or_else(|| exe.to_string())
}

// ---- File dialogs ----

fn dialog(save: bool, folder: bool, filter: Option<(&str, &str)>, default_name: Option<&str>) -> Option<PathBuf> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{FileOpenDialog, FileSaveDialog, IFileDialog, IFileOpenDialog, IFileSaveDialog, FOS_PICKFOLDERS, SIGDN_FILESYSPATH};
    use windows::core::Interface;
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let dialog: IFileDialog = if save {
            CoCreateInstance::<_, IFileSaveDialog>(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?.cast().ok()?
        } else {
            CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?.cast().ok()?
        };
        if folder {
            let options = dialog.GetOptions().ok()?;
            dialog.SetOptions(options | FOS_PICKFOLDERS).ok()?;
        }
        let (name, spec) = filter.map(|(n, s)| (HSTRING::from(n), HSTRING::from(s))).unwrap_or_default();
        if filter.is_some() {
            let specs = [COMDLG_FILTERSPEC { pszName: PCWSTR(name.as_ptr()), pszSpec: PCWSTR(spec.as_ptr()) }];
            let _ = dialog.SetFileTypes(&specs);
        }
        if let Some(default_name) = default_name {
            let _ = dialog.SetFileName(&HSTRING::from(default_name));
        }
        dialog.Show(None).ok()?;
        let item = dialog.GetResult().ok()?;
        let path = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let text = path.to_string().ok();
        CoTaskMemFree(Some(path.0 as *const _));
        text.map(PathBuf::from)
    }
}

pub fn choose_file(name: &str, spec: &str) -> Option<PathBuf> {
    dialog(false, false, Some((name, spec)), None)
}

pub fn choose_folder() -> Option<PathBuf> {
    dialog(false, true, None, None)
}

pub fn save_file(name: &str, spec: &str, default_name: &str) -> Option<PathBuf> {
    dialog(true, false, Some((name, spec)), Some(default_name))
}

/// Memory and GPU, for the cleanup recommendation.
pub struct Hardware {
    pub memory_gb: f64,
    pub gpu_gb: Option<f64>,
    pub gpu_name: Option<String>,
    pub recommended: String,
}

pub fn hardware() -> Hardware {
    let hw = fnspeak_ffi::detect_hardware();
    let (gpu_gb, gpu_name) = gpu();
    let mode = fnspeak_ffi::recommended_mode_for(hw.total_memory_gb, false, gpu_gb, None);
    Hardware { memory_gb: hw.total_memory_gb, gpu_gb, gpu_name, recommended: crate::engine::mode_name(mode).to_string() }
}

/// The graphics card with the most dedicated memory, through DXGI.
fn gpu() -> (Option<f64>, Option<String>) {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE};
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else { return (None, None) };
        let mut best: Option<(u64, String)> = None;
        let mut i = 0;
        while let Ok(adapter) = factory.EnumAdapters1(i) {
            i += 1;
            let Ok(desc) = adapter.GetDesc1() else { continue };
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            let memory = desc.DedicatedVideoMemory as u64;
            let name = String::from_utf16_lossy(&desc.Description).trim_end_matches('\0').to_string();
            if best.as_ref().is_none_or(|(m, _)| memory > *m) {
                best = Some((memory, name));
            }
        }
        match best {
            Some((memory, name)) if memory > 0 => (Some(memory as f64 / 1_073_741_824.0), Some(name)),
            _ => (None, None),
        }
    }
}
