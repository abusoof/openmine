//! The window's frame: its look, its size and place, its icon, and the files dropped on it.

use super::tasks::{sleep, spawn};
use super::{Page, Tab, Ui, view, words};
use slint::ComponentHandle;
use slint::winit_030::winit::dpi::PhysicalSize;
use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::winit::platform::windows::{IconExtWindows, WindowAttributesExtWindows};
use slint::winit_030::winit::window::{Icon, Theme, WindowAttributes};
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{BackendSelector, PlatformError};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

const WIDTH: u32 = 1180;
const HEIGHT: u32 = 780;
/// The program's own icon, from build.rs.
const ICON: u16 = 1;

/// Picks how the window is drawn: by the processor, only where something changed. That needs far
/// less memory than a graphics driver does. `SLINT_BACKEND` picks another way, for a check.
pub fn choose_look() -> Result<(), PlatformError> {
    if std::env::var_os("SLINT_BACKEND").is_some() {
        return Ok(());
    }
    BackendSelector::new().backend_name("winit".into()).renderer_name("software".into()).with_winit_window_attributes_hook(dress).select()
}

/// A dark title bar, and the app's icon there and in the taskbar.
fn dress(attributes: WindowAttributes) -> WindowAttributes {
    let icon = |side: u32| Icon::from_resource(ICON, Some(PhysicalSize::new(side, side))).ok();
    let dots = oc24::win::frame::dots();
    attributes.with_theme(Some(Theme::Dark)).with_window_icon(icon(16 * dots / 96)).with_taskbar_icon(icon(32 * dots / 96))
}

/// Windows 10 has neither of the fonts the window is drawn with: it gets the ones they replaced.
fn choose_fonts(window: &view::AppWindow) {
    let fonts = PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into())).join("Fonts");
    let theme = window.global::<view::Theme>();
    if !fonts.join("SegUIVar.ttf").is_file() {
        theme.set_font("Segoe UI".into());
    }
    if !fonts.join("CascadiaMono.ttf").is_file() {
        theme.set_mono("Consolas".into());
    }
}

impl Ui {
    pub fn connect_frame(&self) {
        choose_fonts(&self.window);
        let window = self.window.window();
        if let Some(place) = oc24::win::frame::centered(WIDTH, HEIGHT) {
            window.set_position(slint::PhysicalPosition::new(place.x, place.y));
            window.set_size(slint::PhysicalSize::new(place.width, place.height));
        }
        let ui = self.clone();
        // Windows tells of each dropped file on its own; they are added together.
        let dropped: Rc<RefCell<Vec<String>>> = Rc::default();
        window.on_winit_window_event(move |_, event| {
            let app = ui.window.global::<view::App>();
            match event {
                WindowEvent::HoveredFile(_) => app.set_dropping(true),
                WindowEvent::HoveredFileCancelled => app.set_dropping(false),
                WindowEvent::DroppedFile(path) => {
                    app.set_dropping(false);
                    dropped.borrow_mut().push(path.to_string_lossy().into_owned());
                    if dropped.borrow().len() == 1 {
                        let (ui, dropped) = (ui.clone(), dropped.clone());
                        spawn(async move {
                            sleep(50).await;
                            ui.add_dropped(dropped.take());
                        });
                    }
                }
                _ => {}
            }
            EventResult::Propagate
        });
    }

    /// Files dropped on the window: mods go into the open world, a world file becomes a world.
    fn add_dropped(&self, paths: Vec<String>) {
        let ends = |path: &str, endings: &[&str]| {
            let ending = Path::new(path).extension().map(|e| e.to_string_lossy().to_ascii_lowercase());
            ending.is_some_and(|e| endings.contains(&e.as_str()))
        };
        let (up, has_versions, on_world, tab) = {
            let state = self.state.borrow();
            (state.up, !state.versions.is_empty(), state.page == Page::World, state.tab)
        };
        if !up {
            return;
        }
        let packs: Vec<&String> = paths.iter().filter(|p| ends(p, &["mcpack", "mcaddon", "zip", "mctemplate"])).collect();
        if on_world
            && !packs.is_empty()
            && let Some(world) = self.current()
        {
            for path in packs {
                self.add_mod_file(&world.id, path);
            }
            if tab != Tab::Mods {
                self.open_tab(Tab::Mods, false);
            }
        } else if let Some(world) = paths.iter().find(|p| ends(p, &["mcworld"])) {
            if has_versions {
                self.open_world_form("World from a file", "Add", &words::stem(world), world);
            } else {
                self.warn("Get the Minecraft server first (Settings).");
            }
        } else if packs.is_empty() {
            self.warn("Drop .mcpack, .mcaddon or .zip mods, or a .mcworld world.");
        } else {
            self.warn("Open a world first, then drop mods on it.");
        }
    }
}
