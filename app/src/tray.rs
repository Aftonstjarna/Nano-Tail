//! System tray icon and right-click tab navigation menu.

use crate::Tab;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

const ICON_PNG: &[u8] = include_bytes!("../../packaging/nano.png");
const ICON_SIZE: u32 = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    Open,
    Tab(Tab),
    Quit,
}

pub const TAB_ITEMS: &[(&str, Tab)] = &[
    ("Library", Tab::Library),
    ("Updates", Tab::Updates),
    ("History", Tab::History),
    ("Bookmarks", Tab::Bookmarks),
    ("Downloaded", Tab::Saved),
    ("Downloads", Tab::Downloads),
    ("Sources", Tab::Sources),
    ("Extensions", Tab::Extensions),
    ("Settings", Tab::Settings),
];

fn decode_tray_icon_rgba() -> Option<(Vec<u8>, u32, u32)> {
    let img = image::load_from_memory(ICON_PNG).ok()?;
    let resized = img.resize_exact(ICON_SIZE, ICON_SIZE, image::imageops::FilterType::Lanczos3);
    let rgba = resized.to_rgba8();
    let (w, h) = rgba.dimensions();
    Some((rgba.into_raw(), w, h))
}

#[cfg(any(target_os = "linux", test))]
fn rgba_to_argb(rgba: &[u8]) -> Vec<u8> {
    let mut argb = Vec::with_capacity(rgba.len());
    for px in rgba.chunks_exact(4) {
        argb.push(px[3]);
        argb.push(px[0]);
        argb.push(px[1]);
        argb.push(px[2]);
    }
    argb
}

#[cfg(target_os = "linux")]
pub struct TrayHandle(#[allow(dead_code)] ksni::blocking::Handle<NanoTray>);

#[cfg(not(target_os = "linux"))]
pub struct TrayHandle(#[allow(dead_code)] tray_icon::TrayIcon);

#[cfg(target_os = "linux")]
struct NanoTray {
    tx: UnboundedSender<TrayAction>,
    icon: Vec<ksni::Icon>,
}

#[cfg(target_os = "linux")]
impl ksni::Tray for NanoTray {
    fn id(&self) -> String {
        crate::APP_ID.into()
    }

    fn title(&self) -> String {
        "Nano-Tail".into()
    }

    fn icon_name(&self) -> String {
        crate::APP_ID.into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.icon.clone()
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self.tx.unbounded_send(TrayAction::Open);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::MenuItem;
        use ksni::menu::StandardItem;

        let mut items: Vec<MenuItem<Self>> = Vec::with_capacity(TAB_ITEMS.len() + 4);
        items.push(
            StandardItem {
                label: "Open Nano-Tail".into(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.unbounded_send(TrayAction::Open);
                }),
                ..Default::default()
            }
            .into(),
        );
        items.push(MenuItem::Separator);
        for &(label, tab) in TAB_ITEMS {
            items.push(
                StandardItem {
                    label: label.into(),
                    activate: Box::new(move |this: &mut Self| {
                        let _ = this.tx.unbounded_send(TrayAction::Tab(tab));
                    }),
                    ..Default::default()
                }
                .into(),
            );
        }
        items.push(MenuItem::Separator);
        items.push(
            StandardItem {
                label: "Quit".into(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.unbounded_send(TrayAction::Quit);
                }),
                ..Default::default()
            }
            .into(),
        );
        items
    }
}

#[cfg(target_os = "linux")]
pub fn start() -> Option<(TrayHandle, UnboundedReceiver<TrayAction>)> {
    use ksni::blocking::TrayMethods;

    if cfg!(test) {
        return None;
    }
    let (tx, rx) = unbounded();
    let icon = decode_tray_icon_rgba()
        .map(|(rgba, w, h)| {
            vec![ksni::Icon {
                width: w as i32,
                height: h as i32,
                data: rgba_to_argb(&rgba),
            }]
        })
        .unwrap_or_default();
    let tray = NanoTray { tx, icon };
    match tray.disable_dbus_name(ashpd::is_sandboxed()).spawn() {
        Ok(handle) => Some((TrayHandle(handle), rx)),
        Err(err) => {
            crate::logs::push(
                crate::logs::LogLevel::Warn,
                "tray",
                format!("system tray unavailable: {err}"),
            );
            None
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub fn start() -> Option<(TrayHandle, UnboundedReceiver<TrayAction>)> {
    use std::collections::HashMap;
    use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
    use tray_icon::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

    if cfg!(test) {
        return None;
    }
    let (tx, rx) = unbounded();
    let menu = Menu::new();
    let mut actions: HashMap<MenuId, TrayAction> = HashMap::new();

    let open = MenuItem::new("Open Nano-Tail", true, None);
    actions.insert(open.id().clone(), TrayAction::Open);
    let _ = menu.append(&open);
    let _ = menu.append(&PredefinedMenuItem::separator());

    for &(label, tab) in TAB_ITEMS {
        let item = MenuItem::new(label, true, None);
        actions.insert(item.id().clone(), TrayAction::Tab(tab));
        let _ = menu.append(&item);
    }

    let _ = menu.append(&PredefinedMenuItem::separator());
    let quit = MenuItem::new("Quit", true, None);
    actions.insert(quit.id().clone(), TrayAction::Quit);
    let _ = menu.append(&quit);

    let menu_tx = tx.clone();
    MenuEvent::set_event_handler(Some(move |ev: MenuEvent| {
        if let Some(&action) = actions.get(&ev.id) {
            let _ = menu_tx.unbounded_send(action);
        }
    }));

    let click_tx = tx;
    TrayIconEvent::set_event_handler(Some(move |ev: TrayIconEvent| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = ev
        {
            let _ = click_tx.unbounded_send(TrayAction::Open);
        }
    }));

    let mut builder = TrayIconBuilder::new()
        .with_tooltip("Nano-Tail")
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false);
    if let Some((rgba, w, h)) = decode_tray_icon_rgba()
        && let Ok(icon) = tray_icon::Icon::from_rgba(rgba, w, h)
    {
        builder = builder.with_icon(icon);
    }

    match builder.build() {
        Ok(icon) => Some((TrayHandle(icon), rx)),
        Err(err) => {
            crate::logs::push(
                crate::logs::LogLevel::Warn,
                "tray",
                format!("system tray unavailable: {err}"),
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn rgba_to_argb_converts_pixels_to_network_order() {
        let rgba = [10, 20, 30, 255, 1, 2, 3, 4];
        assert_eq!(rgba_to_argb(&rgba), vec![255, 10, 20, 30, 4, 1, 2, 3]);
    }

    #[test]
    fn embedded_icon_decodes_to_32x32_rgba() {
        let (rgba, w, h) = decode_tray_icon_rgba().expect("decode embedded nano.png");
        assert_eq!((w, h), (32, 32));
        assert_eq!(rgba.len(), 32 * 32 * 4);
    }

    #[test]
    fn tab_items_have_unique_non_empty_labels() {
        let mut labels = HashSet::new();
        for &(label, _) in TAB_ITEMS {
            assert!(!label.is_empty());
            assert!(labels.insert(label), "duplicate tray label: {label}");
        }
    }
}
