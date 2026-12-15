//! Open a file in a registered Linux app, or change its MIME default from Properties.

use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::assets::IconName as L;
use gpui_kit::{App, AppContext as _, Entity, Window};
use rf_win::open_with::{Application, applications_for};

use crate::fluent_menu::{self, Item, Menu, MenuIcon, MenuView, Pending};
use crate::t;

type OnDefault = Rc<dyn Fn(String, &mut App)>;

#[derive(Clone)]
enum Action {
    Open,
    SetDefault(OnDefault),
}

pub fn populate(menu: &Entity<MenuView>, files: Vec<PathBuf>, cx: &mut App) {
    let menu = menu.downgrade();
    cx.spawn(async move |cx| {
        let (files, apps) = cx.background_spawn(async move {
            let apps = applications_for(&files);
            (files, apps)
        }).await;
        let _ = cx.update(|cx| {
            if let Some(menu) = menu.upgrade() {
                let rows = rows(files, apps, Action::Open);
                menu.update(cx, |menu, cx| menu.set_pending("openwith", Pending::Ready(Rc::new(rows)), cx));
            }
        });
    }).detach();
}

pub fn show(files: Vec<PathBuf>, window: &mut Window, cx: &mut App) {
    show_with(files, Action::Open, window, cx);
}

pub fn change_default(file: PathBuf, on_default: impl Fn(String, &mut App) + 'static, window: &mut Window, cx: &mut App) {
    show_with(vec![file], Action::SetDefault(Rc::new(on_default)), window, cx);
}

fn show_with(files: Vec<PathBuf>, action: Action, window: &mut Window, cx: &mut App) {
    if files.is_empty() {
        return;
    }
    let position = window.mouse_position();
    window.spawn(cx, async move |cx| {
        let (files, apps) = cx.background_spawn(async move {
            let apps = applications_for(&files);
            (files, apps)
        }).await;
        let _ = cx.update(|window, cx| {
            fluent_menu::show(Menu { quick: vec![], items: rows(files, apps, action) }, position, window, cx);
        });
    }).detach();
}

fn rows(files: Vec<PathBuf>, apps: anyhow::Result<Vec<Application>>, action: Action) -> Vec<Item> {
    let apps = match apps {
        Ok(apps) if !apps.is_empty() => apps,
        Ok(_) => return vec![unavailable(t!("Bu dosya türü için kayıtlı uygulama yok"))],
        Err(error) => {
            log::warn!("open with: {error:#}");
            return vec![unavailable(t!("Uygulama listesi alınamadı"))];
        }
    };
    let files = Rc::new(files);
    apps.into_iter().map(|app| {
        let files = files.clone();
        let action = action.clone();
        Item::action(app.name.clone(), MenuIcon::Lucide(L::AppWindow), move |window, cx| {
            let files = files.as_ref().clone();
            let app = app.clone();
            let action = action.clone();
            let set_default = matches!(action, Action::SetDefault(_));
            let name = app.name.clone();
            window.spawn(cx, async move |cx| {
                let result = cx.background_spawn(async move {
                    if set_default { app.set_default(&files[0]) } else { app.launch(&files) }
                }).await;
                let _ = cx.update(|window, cx| match result {
                    Ok(()) => {
                        if let Action::SetDefault(on_default) = action {
                            on_default(name, cx);
                        }
                    }
                    Err(error) => {
                        let title = if set_default { t!("Varsayılan uygulama değiştirilemedi") } else { t!("Program başlatılamadı") };
                        crate::prompt::show(
                            format!("{title}: {name}"),
                            Some(format!("{error:#}")),
                            None,
                            vec![crate::prompt::Button::new(t!("Tamam"), crate::prompt::Kind::Primary, |_, _, _| Ok(()))],
                            window,
                            cx,
                        );
                    }
                });
            }).detach();
        })
    }).collect()
}

fn unavailable(label: &str) -> Item {
    Item::action(label.to_owned(), MenuIcon::Lucide(L::AppWindow), |_, _| {}).enabled(false)
}
