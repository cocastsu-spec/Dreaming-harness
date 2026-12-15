//! The menu and the directory handles live only for this desktop window.
//! Never publish paths or labels via WebView events.
use super::*;
use crate::local::navigation::{
    recent::{Recent, Row},
    Destination, Origin,
};
use std::sync::Mutex;

pub(super) struct Projects {
    list: Mutex<Recent>,
    pub menu: Submenu<tauri::Wry>,
}

impl Projects {
    pub fn new(app: &tauri::App) -> tauri::Result<Arc<Self>> {
        Ok(Arc::new(Self {
            list: Mutex::default(),
            menu: Submenu::new(app, "Recent projects", false)?,
        }))
    }

    pub fn select(&self, origin: &Origin, id: &str) -> std::io::Result<Option<Destination>> {
        let mut list = self
            .list
            .lock()
            .map_err(|_| std::io::ErrorKind::InvalidData)?;
        if id == list.clear_id() {
            list.clear();
            drop(list);
            let _ = self.render(vec![], String::new());
            return Ok(None);
        }
        list.resolve(origin, id)
    }

    pub fn visited(&self, next: Arc<Destination>) {
        let Ok(mut list) = self.list.lock() else {
            return;
        };
        let entries = list.visited(next);
        let clear = list.clear_id();
        drop(list);
        // Old IDs have already expired even if a native menu refresh fails.
        let _ = self.render(entries, clear);
    }

    fn render(&self, rows: Vec<Row>, clear: String) -> tauri::Result<()> {
        let menu = &self.menu;
        menu.set_enabled(false)?;
        for i in (0..menu.items()?.len()).rev() {
            menu.remove_at(i)?;
        }
        if rows.is_empty() {
            return Ok(());
        }
        for row in rows {
            let item = MenuItem::with_id(
                menu.app_handle(),
                row.id,
                row.label,
                row.enabled,
                None::<&str>,
            )?;
            menu.append(&item)?;
        }
        menu.append(&MenuItem::with_id(
            menu.app_handle(),
            clear,
            "Clear recent list",
            true,
            None::<&str>,
        )?)?;
        menu.set_enabled(true)
    }
}
