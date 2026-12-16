use super::{Job, Loader, State};
use gio::{glib, prelude::*};
use rune::AppHandle;
use std::{
    cell::Cell,
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Instant,
};

const NAME: &str = "org.gnome.NautilusPreviewer";
const PATH: &str = "/org/gnome/NautilusPreviewer";
const IFACE: &str = "org.gnome.NautilusPreviewer2";
const XML: &str = r#"<node><interface name="org.gnome.NautilusPreviewer2">
  <method name="ShowFile">
    <arg type="s" direction="in" name="uri"/>
    <arg type="s" direction="in" name="windowHandle"/>
    <arg type="b" direction="in" name="closeIfAlreadyShown"/>
    <arg type="s" direction="in" name="activationToken"/>
  </method>
  <method name="Close"/>
  <property name="Visible" type="b" access="read"/>
  <property name="ParentHandle" type="s" access="read"/>
  <signal name="SelectionEvent"><arg type="u" name="direction"/></signal>
</interface></node>"#;

struct Selection {
    token: Option<String>,
    path: PathBuf,
    parent: String,
    id: u64,
}

#[derive(Clone)]
pub(super) struct Service {
    bus: gio::DBusConnection,
    active: Arc<Mutex<Option<Selection>>>,
}

impl Service {
    // The worker and the slow-file deadline race to map the window. Only the
    // current selection can claim its activation token, and only once.
    pub fn show(&self, id: u64, app: &AppHandle<State>) {
        let mut active = self.active.lock().unwrap();
        if let Some(s) = active.as_mut()
            && s.id == id
            && let Some(token) = s.token.take()
        {
            app.activate(token);
        }
    }

    fn close(&self, app: &AppHandle<State>, jobs: &Loader) {
        if let Some(s) = self.active.lock().unwrap().take() {
            jobs.close(s.id);
            self.changed(None);
            app.close();
        }
    }

    pub fn select(&self, direction: u32) {
        let _ = self.bus.emit_signal(
            None,
            PATH,
            IFACE,
            "SelectionEvent",
            Some(&(direction,).to_variant()),
        );
    }

    fn changed(&self, parent: Option<&str>) {
        let props = HashMap::from([
            ("Visible", parent.is_some().to_variant()),
            ("ParentHandle", parent.unwrap_or_default().to_variant()),
        ]);
        let args = (IFACE, props, Vec::<String>::new()).to_variant();
        let _ = self.bus.emit_signal(
            None,
            PATH,
            "org.freedesktop.DBus.Properties",
            "PropertiesChanged",
            Some(&args),
        );
    }

    pub fn closed(&self, id: u64) {
        let mut active = self.active.lock().unwrap();
        if active.as_ref().is_some_and(|s| s.id == id) {
            *active = None;
            self.changed(None);
        }
    }
}

pub(super) fn start(app: AppHandle<State>) -> Result<(), Box<dyn std::error::Error>> {
    let (send, recv) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                let result = register(app).map_err(|e| e.to_string());
                let ok = result.is_ok();
                send.send(result).unwrap();
                if ok {
                    glib::MainLoop::new(Some(&context), false).run();
                }
            })
            .unwrap();
    });
    recv.recv()??;
    Ok(())
}

fn register(app: AppHandle<State>) -> Result<(), Box<dyn std::error::Error>> {
    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)?;
    let service = Service {
        bus: bus.clone(),
        active: Arc::default(),
    };
    let visible = service.active.clone();
    let jobs = Loader::new(app.clone(), true);
    let serial = Cell::new(0u64);
    let iface = gio::DBusNodeInfo::for_xml(XML)?
        .lookup_interface(IFACE)
        .unwrap();
    bus.register_object(PATH, &iface)
        .property(move |_, _, _, _, name| {
            let active = visible.lock().unwrap();
            if name == "Visible" {
                active.is_some().to_variant()
            } else {
                active
                    .as_ref()
                    .map_or("", |s| s.parent.as_str())
                    .to_variant()
            }
        })
        .method_call(move |_, _, _, _, method, args, reply| {
            let start = Instant::now();
            if method == "Close" {
                service.close(&app, &jobs);
                return reply.return_value(None);
            }
            let (uri, parent, toggle, token) =
                args.get::<(String, String, bool, String)>().unwrap();
            let Some(path) = gio::File::for_uri(&uri).path() else {
                return reply.return_dbus_error(
                    "org.freedesktop.DBus.Error.NotSupported",
                    "Only local files are supported",
                );
            };
            let mut active = service.active.lock().unwrap();
            if toggle && active.as_ref().is_some_and(|s| s.path == path) {
                drop(active);
                service.close(&app, &jobs);
                return reply.return_value(None);
            }
            let id = serial.get() + 1;
            serial.set(id);
            service.changed(Some(&parent));
            *active = Some(Selection {
                token: Some(token),
                path: path.clone(),
                parent,
                id,
            });
            drop(active);
            let mut job = Job::new(path, id, start);
            job.service = Some(service.clone());
            let current = job.clone();
            let loader = jobs.clone();
            let link = service.clone();
            app.update(move |s, tx| {
                s.reset();
                s.job = Some(current);
                s.service = Some(link);
                s.loader = Some(loader);
                tx.instant();
            });
            jobs.load(job);
            let deadline = app.clone();
            let link = service.clone();
            glib::MainContext::ref_thread_default().spawn_local(async move {
                glib::timeout_future(std::time::Duration::from_millis(45)).await;
                link.show(id, &deadline);
            });
            reply.return_value(None);
        })
        .build()?;
    // DO_NOT_QUEUE: do not take over a running Sushi instance.
    let result = bus.call_sync(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "RequestName",
        Some(&(NAME, 4u32).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        3000,
        gio::Cancellable::NONE,
    )?;
    if result.get::<(u32,)>() != Some((1,)) {
        return Err("Preview service already in use".into());
    }
    Ok(())
}

pub fn toggle(path: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)?;
    let uri = gio::File::for_path(path).uri();
    let token = std::env::var("XDG_ACTIVATION_TOKEN").unwrap_or_default();
    bus.call_sync(
        Some(NAME),
        PATH,
        IFACE,
        "ShowFile",
        Some(&(uri.as_str(), "", true, token).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        5000,
        gio::Cancellable::NONE,
    )?;
    Ok(())
}
