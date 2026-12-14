// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

pub mod desktop_view;
pub mod devices_view;
pub mod settings_view;
pub mod shell_view;
pub mod transfer_view;

pub use devices_view::DeviceRowModel;

use crate::client_conn::{PairOutcome, RemoteClientSession};
use banyux_remote_host::ipc::{send_ipc_command, IpcCommand, IpcResponse};
use banyux_remote_host::server::PendingPairApproval;
use desktop_view::DesktopView;
use devices_view::DevicesView;
use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use remote_backends::codec::DecodedRgbaFrame;
use remote_core::config::{ConfigStore, KnownHostRecord, KnownHostsStore};
use remote_core::fs_safe::write_regular_file_atomic;
use remote_core::identity::IdentityStore;
use remote_core::permissions::PermissionsMask;
use remote_core::protocol::InputEvent;
use settings_view::SettingsView;
use shell_view::ShellView;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;
use transfer_view::TransferView;

const STYLE_CSS: &str = include_str!("../../resources/style.css");

fn lazy_async_runtime() -> Option<&'static tokio::runtime::Runtime> {
    static RT: OnceLock<Option<tokio::runtime::Runtime>> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .ok()
    })
    .as_ref()
}

fn default_ipc_socket_path() -> PathBuf {
    if let Ok(rt) = std::env::var("XDG_RUNTIME_DIR") {
        let p = PathBuf::from(rt);
        if p.is_absolute() {
            return p.join("banyux-remote/host.sock");
        }
    }
    let euid = unsafe { libc::geteuid() };
    std::env::temp_dir().join(format!("banyux-remote-{euid}/host.sock"))
}

pub fn load_banyux_remote_css() {
    let provider = gtk4::CssProvider::new();
    #[allow(deprecated)]
    provider.load_from_data(STYLE_CSS);
    if let Some(display) = gdk::Display::default() {
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

enum ShellWorkerCmd {
    Input(Vec<u8>),
    Close,
}

enum DesktopWorkerCmd {
    Input(InputEvent),
    Clipboard(String),
    Stop,
}

#[derive(Clone)]
pub struct RemoteAppWindow {
    window: gtk4::Window,
    stack: gtk4::Stack,
    nav_buttons: HashMap<String, gtk4::Button>,
    status_pill: gtk4::Label,
    devices_view: DevicesView,
    shell_view: ShellView,
    desktop_view: DesktopView,
    transfer_view: TransferView,
    settings_view: SettingsView,
    idle_timer_count: Arc<AtomicUsize>,
    spki_by_endpoint: Rc<RefCell<HashMap<String, String>>>,
    shown_pending_dialogs: Rc<RefCell<HashSet<String>>>,
    ticket_watcher_running: Rc<Cell<bool>>,
    ticket_watcher_until: Rc<Cell<Option<Instant>>>,
}

fn clamped_remote_window_size() -> (i32, i32) {
    gdk::Display::default()
        .and_then(|d| d.monitors().item(0))
        .and_downcast::<gdk::Monitor>()
        .map(|m| {
            let g = m.geometry();
            (g.width().clamp(720, 1060), g.height().clamp(480, 680))
        })
        .unwrap_or((1060, 680))
}

impl RemoteAppWindow {
    pub fn new_standalone() -> Self {
        let (def_w, def_h) = clamped_remote_window_size();
        let win = gtk4::Window::builder()
            .title("BANYUX Desktop Remote")
            .default_width(def_w)
            .default_height(def_h)
            .build();
        Self::build_with_window(win)
    }

    pub fn new_for_app(app: &gtk4::Application) -> Self {
        let (def_w, def_h) = clamped_remote_window_size();
        let win = gtk4::ApplicationWindow::builder()
            .application(app)
            .title("BANYUX Desktop Remote")
            .default_width(def_w)
            .default_height(def_h)
            .build();
        Self::build_with_window(win.upcast::<gtk4::Window>())
    }

    fn build_with_window(window: gtk4::Window) -> Self {
        window.set_size_request(640, 440);
        window.add_css_class("bdr-root");

        let outer = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        outer.set_hexpand(true);
        outer.set_vexpand(true);

        // Stitch Top Navigation Bar
        let topbar = gtk4::Box::new(gtk4::Orientation::Horizontal, 14);
        topbar.add_css_class("bdr-topbar");

        let brand_col = gtk4::Box::new(gtk4::Orientation::Vertical, 1);
        let brand_title = gtk4::Label::new(Some("BANYUX Desktop Remote"));
        brand_title.add_css_class("bdr-brand-title");
        brand_title.set_xalign(0.0);
        let brand_sub = gtk4::Label::new(Some("TLS 1.3 mTLS · Shell & Desktop"));
        brand_sub.add_css_class("bdr-brand-sub");
        brand_sub.set_xalign(0.0);
        brand_col.append(&brand_title);
        brand_col.append(&brand_sub);

        let nav_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        nav_box.set_hexpand(true);
        nav_box.set_halign(gtk4::Align::Center);

        let tabs = [
            ("devices", "Devices"),
            ("shell", "Shell Only"),
            ("desktop", "Desktop Mode"),
            ("transfer", "File Transfer"),
            ("settings", "Settings & Host"),
        ];

        let mut nav_buttons = HashMap::new();
        for (id, title) in tabs {
            let btn = gtk4::Button::with_label(title);
            btn.add_css_class("bdr-nav-pill");
            if id == "devices" {
                btn.add_css_class("active-tab");
            }
            nav_box.append(&btn);
            nav_buttons.insert(id.to_string(), btn);
        }

        let nav_scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Automatic)
            .vscrollbar_policy(gtk4::PolicyType::Never)
            .propagate_natural_width(false)
            .hexpand(true)
            .child(&nav_box)
            .build();

        let status_pill = gtk4::Label::new(Some("Idle · Event-Driven"));
        status_pill.add_css_class("bdr-status-pill");
        status_pill.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        status_pill.set_max_width_chars(24);

        let theme_btn = gtk4::Button::with_label("Theme");
        theme_btn.add_css_class("bdr-btn-ghost");

        topbar.append(&brand_col);
        topbar.append(&nav_scroll);
        topbar.append(&status_pill);
        topbar.append(&theme_btn);

        let stack = gtk4::Stack::new();
        stack.set_hhomogeneous(false);
        stack.set_vhomogeneous(false);
        stack.set_transition_type(gtk4::StackTransitionType::Crossfade);
        stack.set_transition_duration(120);
        stack.set_hexpand(true);
        stack.set_vexpand(true);

        let devices_view = DevicesView::new();
        let shell_view = ShellView::new();
        let desktop_view = DesktopView::new();
        let transfer_view = TransferView::new();
        let settings_view = SettingsView::new();

        stack.add_named(devices_view.widget(), Some("devices"));
        stack.add_named(shell_view.widget(), Some("shell"));
        stack.add_named(desktop_view.widget(), Some("desktop"));
        stack.add_named(transfer_view.widget(), Some("transfer"));
        stack.add_named(settings_view.widget(), Some("settings"));
        stack.set_visible_child_name("devices");

        outer.append(&topbar);
        outer.append(&stack);
        window.set_child(Some(&outer));

        {
            let win_fs = window.clone();
            let key_ctrl = gtk4::EventControllerKey::new();
            key_ctrl.connect_key_pressed(move |_, key, _, _| {
                if key == gdk::Key::F11 {
                    if win_fs.is_fullscreen() {
                        win_fs.unfullscreen();
                    } else {
                        win_fs.fullscreen();
                    }
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            });
            window.add_controller(key_ctrl);
        }

        let spki_by_endpoint = Rc::new(RefCell::new(HashMap::new()));

        let this = Self {
            window,
            stack,
            nav_buttons,
            status_pill,
            devices_view,
            shell_view,
            desktop_view,
            transfer_view,
            settings_view,
            idle_timer_count: Arc::new(AtomicUsize::new(0)),
            spki_by_endpoint,
            shown_pending_dialogs: Rc::new(RefCell::new(HashSet::new())),
            ticket_watcher_running: Rc::new(Cell::new(false)),
            ticket_watcher_until: Rc::new(Cell::new(None)),
        };

        this.load_persisted_devices();
        this.wire_navigation(&theme_btn);
        this.wire_async_actions();
        this
    }

    fn load_persisted_devices(&self) {
        let Ok(cfg_dir) = ConfigStore::default_user_dir() else {
            return;
        };
        let mut rows = Vec::new();
        if let Ok(known) = KnownHostsStore::open(cfg_dir.clone()) {
            for rec in known.list_known_hosts() {
                let ep = rec.last_endpoint.clone();
                self.spki_by_endpoint
                    .borrow_mut()
                    .insert(ep.clone(), rec.spki_sha256.clone());
                rows.push(DeviceRowModel {
                    device_id: rec.host_device_id,
                    name: rec.host_name,
                    endpoint: ep,
                    permissions: PermissionsMask::from_bits_truncate(rec.granted_permissions_bits),
                    online: true,
                });
            }
        }
        if let Ok(host_store) = ConfigStore::open(cfg_dir) {
            for (rec, mask) in host_store.list_devices() {
                if rec.revoked || rows.iter().any(|r| r.device_id == rec.device_id) {
                    continue;
                }
                let last_ip = rec
                    .last_addresses
                    .first()
                    .map(String::as_str)
                    .unwrap_or("paired-client");
                rows.push(DeviceRowModel {
                    device_id: rec.device_id,
                    name: rec.name,
                    endpoint: format!("{last_ip} · Paired Client"),
                    permissions: mask,
                    online: true,
                });
            }
        }
        self.devices_view.set_rows(&rows);
    }

    fn wire_navigation(&self, theme_btn: &gtk4::Button) {
        for (tab_id, btn) in &self.nav_buttons {
            let tid = tab_id.clone();
            let win_clone = self.clone();
            btn.connect_clicked(move |_| {
                win_clone.switch_tab(&tid);
            });
        }

        let win_theme = self.clone();
        theme_btn.connect_clicked(move |_| {
            let next = !win_theme.is_light_theme();
            win_theme.set_light_theme(next);
        });

        let win_sh = self.clone();
        self.devices_view.connect_open_shell(move |dev| {
            let clean_ep = dev
                .endpoint
                .split('·')
                .next()
                .unwrap_or(&dev.endpoint)
                .trim();
            win_sh.shell_view.endpoint_entry.set_text(clean_ep);
            if let Some(spki) = win_sh.spki_by_endpoint.borrow().get(&dev.endpoint) {
                win_sh.shell_view.spki_entry.set_text(spki);
            }
            win_sh.switch_tab("shell");
        });

        let win_dk = self.clone();
        self.devices_view.connect_open_desktop(move |dev| {
            let clean_ep = dev
                .endpoint
                .split('·')
                .next()
                .unwrap_or(&dev.endpoint)
                .trim();
            win_dk.desktop_view.endpoint_entry.set_text(clean_ep);
            if let Some(spki) = win_dk.spki_by_endpoint.borrow().get(&dev.endpoint) {
                win_dk.desktop_view.spki_entry.set_text(spki);
            }
            win_dk.switch_tab("desktop");
        });
    }

    fn wire_async_actions(&self) {
        // 1. Local Host Pairing Ticket via Unix IPC socket (0600 SO_PEERCRED) + Live Approval Watcher
        {
            let win_ticket = self.clone();
            self.devices_view.gen_ticket_btn.connect_clicked(move |_| {
                let Some(rt_bg) = lazy_async_runtime() else {
                    return;
                };
                let (tx, mut rx) = mpsc::unbounded_channel::<Result<String, String>>();
                rt_bg.spawn(async move {
                    let res = async {
                        let sock = default_ipc_socket_path();
                        match send_ipc_command(
                            &sock,
                            &IpcCommand::IssuePairingCode { ttl_secs: 180 },
                        )
                        .await
                        .map_err(|e| e.to_string())?
                        {
                            IpcResponse::PairingCode { code, .. } => Ok(code),
                            IpcResponse::Error { message } => Err(message),
                            _ => Err("Unexpected IPC reply".to_string()),
                        }
                    }
                    .await;
                    let _ = tx.send(res);
                });
                let wt = win_ticket.clone();
                glib::MainContext::default().spawn_local(async move {
                    if let Some(res) = rx.recv().await {
                        match res {
                            Ok(code) => {
                                wt.devices_view.ticket_label.set_text(&code);
                                wt.devices_view.feedback_label.set_text(
                                    "Code active (180s) · Enter on phone to approve popup",
                                );
                                wt.start_pairing_ticket_watcher(Duration::from_secs(180));
                            }
                            Err(err) => {
                                wt.devices_view
                                    .feedback_label
                                    .set_text(&format!("Host daemon inactive ({err})"));
                            }
                        }
                    }
                });
            });
        }

        // 2. Pair Remote Host (with mutual server proof + explicit user SAS confirmation before pinning!)
        let pending_sas_pin: Rc<RefCell<Option<(String, PairOutcome)>>> =
            Rc::new(RefCell::new(None));
        {
            let pending_confirm = Rc::clone(&pending_sas_pin);
            let win_confirm = self.clone();
            self.devices_view
                .confirm_sas_btn
                .connect_clicked(move |btn| {
                    let Some((ep, out)) = pending_confirm.borrow_mut().take() else {
                        btn.set_visible(false);
                        return;
                    };
                    btn.set_visible(false);
                    if let Ok(cfg_dir) = ConfigStore::default_user_dir() {
                        if let Ok(known) = KnownHostsStore::open(cfg_dir) {
                            let now = SystemTime::now()
                                .duration_since(UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_secs();
                            let _ = known.upsert_known_host(KnownHostRecord {
                                host_device_id: out.host_device_id.clone(),
                                host_name: out.host_name.clone(),
                                spki_sha256: out.host_spki_sha256.clone(),
                                paired_at_unix: now,
                                last_endpoint: ep.clone(),
                                granted_permissions_bits: out.granted_permissions.bits(),
                                endpoints: vec![ep.clone()],
                            });
                        }
                    }
                    win_confirm
                        .spki_by_endpoint
                        .borrow_mut()
                        .insert(ep.clone(), out.host_spki_sha256.clone());
                    win_confirm.shell_view.endpoint_entry.set_text(&ep);
                    win_confirm
                        .shell_view
                        .spki_entry
                        .set_text(&out.host_spki_sha256);
                    win_confirm.desktop_view.endpoint_entry.set_text(&ep);
                    win_confirm
                        .desktop_view
                        .spki_entry
                        .set_text(&out.host_spki_sha256);
                    win_confirm.transfer_view.endpoint_entry.set_text(&ep);
                    win_confirm
                        .transfer_view
                        .spki_entry
                        .set_text(&out.host_spki_sha256);
                    win_confirm.devices_view.feedback_label.set_text(&format!(
                        "Pinned '{}' (SAS {} verified)",
                        out.host_name, out.sas_6char
                    ));
                    win_confirm.load_persisted_devices();
                });

            let win_c = self.clone();
            let pending_pair = Rc::clone(&pending_sas_pin);
            self.devices_view.pair_btn.connect_clicked(move |_| {
                let addr_str = win_c.devices_view.addr_entry.text().trim().to_string();
                let code_str = win_c.devices_view.code_entry.text().trim().to_string();
                let Ok(addr) = addr_str.parse::<SocketAddr>() else {
                    win_c
                        .devices_view
                        .feedback_label
                        .set_text("Enter a valid IP:Port (e.g. 192.168.1.10:49420)");
                    return;
                };
                if code_str.is_empty() {
                    win_c
                        .devices_view
                        .feedback_label
                        .set_text("Enter the 8-character pairing code");
                    return;
                }
                let Some(rt_bg) = lazy_async_runtime() else {
                    return;
                };

                win_c
                    .devices_view
                    .feedback_label
                    .set_text("Pairing over TLS 1.3...");
                let (tx, mut rx) = mpsc::unbounded_channel();
                rt_bg.spawn(async move {
                    let res = async {
                        let cfg_dir = ConfigStore::default_user_dir().map_err(|e| e.to_string())?;
                        let id = IdentityStore::load_or_create_prefer_keyring(&cfg_dir, "client")
                            .map_err(|e| e.to_string())?;
                        let out = RemoteClientSession::pair_with_code(
                            addr,
                            &id,
                            "BANYUX-GTK-Client",
                            &code_str,
                        )
                        .await
                        .map_err(|e| e.to_string())?;
                        Ok::<_, String>((addr.to_string(), out))
                    }
                    .await;
                    let _ = tx.send(res);
                });

                let wc = win_c.clone();
                let p_slot = Rc::clone(&pending_pair);
                glib::MainContext::default().spawn_local(async move {
                    if let Some(res) = rx.recv().await {
                        match res {
                            Ok((ep, out)) => {
                                wc.devices_view.feedback_label.set_text(&format!(
                                    "Verify SAS '{}' matches host '{}', then click Confirm SAS",
                                    out.sas_6char, out.host_name
                                ));
                                *p_slot.borrow_mut() = Some((ep, out));
                                wc.devices_view.confirm_sas_btn.set_visible(true);
                            }
                            Err(err) => {
                                wc.devices_view.confirm_sas_btn.set_visible(false);
                                wc.devices_view
                                    .feedback_label
                                    .set_text(&format!("Pairing failed: {err}"));
                            }
                        }
                    }
                });
            });
        }

        // 3. Interactive Shell Only (VTE4 <-> RemoteShellHandle)
        let shell_cmd_tx: Rc<RefCell<Option<mpsc::UnboundedSender<ShellWorkerCmd>>>> =
            Rc::new(RefCell::new(None));
        {
            let tx_input_cell = Rc::clone(&shell_cmd_tx);
            self.shell_view.terminal.connect_user_input(move |bytes| {
                if let Some(tx) = tx_input_cell.borrow().as_ref() {
                    let _ = tx.send(ShellWorkerCmd::Input(bytes.to_vec()));
                }
            });

            let tx_close_cell = Rc::clone(&shell_cmd_tx);
            let st_close = self.shell_view.status_label.clone();
            let pill_close = self.status_pill.clone();
            self.shell_view.disconnect_btn.connect_clicked(move |_| {
                if let Some(tx) = tx_close_cell.borrow_mut().take() {
                    let _ = tx.send(ShellWorkerCmd::Close);
                }
                st_close.set_text("Disconnected");
                pill_close.set_text("Idle · Event-Driven");
            });

            let win_c = self.clone();
            let tx_cell = Rc::clone(&shell_cmd_tx);
            self.shell_view.connect_btn.connect_clicked(move |_| {
                let Ok(addr) = win_c
                    .shell_view
                    .endpoint_entry
                    .text()
                    .trim()
                    .parse::<SocketAddr>()
                else {
                    win_c.shell_view.status_label.set_text("Invalid IP:Port");
                    return;
                };
                let spki = win_c.shell_view.spki_entry.text().trim().to_string();
                if spki.is_empty() {
                    win_c
                        .shell_view
                        .status_label
                        .set_text("Missing pinned SPKI");
                    return;
                }
                let Some(rt_c) = lazy_async_runtime() else {
                    return;
                };
                let (cols, rows) = win_c.shell_view.terminal.dimensions();
                let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<ShellWorkerCmd>();
                let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Result<Vec<u8>, String>>();
                *tx_cell.borrow_mut() = Some(cmd_tx);

                win_c.shell_view.status_label.set_text("Connecting...");
                win_c.status_pill.set_text("Shell Only · Active");

                rt_c.spawn(async move {
                    let cfg_dir = match ConfigStore::default_user_dir() {
                        Ok(d) => d,
                        Err(e) => {
                            let _ = out_tx.send(Err(e.to_string()));
                            return;
                        }
                    };
                    let id = match IdentityStore::load_or_create_prefer_keyring(&cfg_dir, "client")
                    {
                        Ok(i) => i,
                        Err(e) => {
                            let _ = out_tx.send(Err(e.to_string()));
                            return;
                        }
                    };
                    let sess = match RemoteClientSession::connect_pinned(addr, &id, &spki).await {
                        Ok(s) => s,
                        Err(e) => {
                            let _ = out_tx.send(Err(e.to_string()));
                            return;
                        }
                    };
                    let mut shell = match sess.open_shell(cols, rows, "xterm-256color").await {
                        Ok(sh) => sh,
                        Err(e) => {
                            let _ = out_tx.send(Err(e.to_string()));
                            sess.close().await;
                            return;
                        }
                    };

                    loop {
                        tokio::select! {
                            opt_cmd = cmd_rx.recv() => {
                                match opt_cmd {
                                    Some(ShellWorkerCmd::Input(data)) => {
                                        if shell.write_input(&data).await.is_err() {
                                            break;
                                        }
                                    }
                                    Some(ShellWorkerCmd::Close) | None => break,
                                }
                            }
                            opt_out = shell.next_output() => {
                                match opt_out {
                                    Some(bytes) => {
                                        if out_tx.send(Ok(bytes)).is_err() {
                                            break;
                                        }
                                    }
                                    None => break,
                                }
                            }
                        }
                    }
                    drop(shell);
                    sess.close().await;
                });

                let term_ui = win_c.shell_view.terminal.clone();
                let st_ui = win_c.shell_view.status_label.clone();
                let pill_ui = win_c.status_pill.clone();
                glib::MainContext::default().spawn_local(async move {
                    st_ui.set_text("Connected · Encrypted PTY");
                    while let Some(ev) = out_rx.recv().await {
                        match ev {
                            Ok(bytes) => term_ui.feed_bytes(&bytes),
                            Err(err) => {
                                st_ui.set_text(&format!("Error: {err}"));
                                break;
                            }
                        }
                    }
                    pill_ui.set_text("Idle · Event-Driven");
                });
            });
        }

        // 4. Desktop Mode Stream + XTest Input + Opt-in Clipboard
        let desk_cmd_tx: Rc<RefCell<Option<mpsc::UnboundedSender<DesktopWorkerCmd>>>> =
            Rc::new(RefCell::new(None));
        {
            let tx_in = Rc::clone(&desk_cmd_tx);
            self.desktop_view.connect_input_event(move |ev| {
                if let Some(tx) = tx_in.borrow().as_ref() {
                    let _ = tx.send(DesktopWorkerCmd::Input(ev));
                }
            });

            let tx_clip = Rc::clone(&desk_cmd_tx);
            let win_clip = self.window.clone();
            self.desktop_view.clip_btn.connect_clicked(move |_| {
                let tx_opt = tx_clip.borrow().clone();
                if let Some(tx) = tx_opt {
                    let clipboard = WidgetExt::display(&win_clip).clipboard();
                    clipboard.read_text_async(None::<&gtk4::gio::Cancellable>, move |res| {
                        if let Ok(Some(txt)) = res {
                            let _ = tx.send(DesktopWorkerCmd::Clipboard(txt.to_string()));
                        }
                    });
                }
            });

            let tx_stop = Rc::clone(&desk_cmd_tx);
            let st_stop = self.desktop_view.stats_label.clone();
            let pill_stop = self.status_pill.clone();
            self.desktop_view.disconnect_btn.connect_clicked(move |_| {
                if let Some(tx) = tx_stop.borrow_mut().take() {
                    let _ = tx.send(DesktopWorkerCmd::Stop);
                }
                st_stop.set_text("Idle · 0 B/s");
                pill_stop.set_text("Idle · Event-Driven");
            });

            let win_c = self.clone();
            let tx_cell = Rc::clone(&desk_cmd_tx);
            self.desktop_view.connect_btn.connect_clicked(move |_| {
                let Ok(addr) = win_c
                    .desktop_view
                    .endpoint_entry
                    .text()
                    .trim()
                    .parse::<SocketAddr>()
                else {
                    win_c.desktop_view.stats_label.set_text("Invalid IP:Port");
                    return;
                };
                let spki = win_c.desktop_view.spki_entry.text().trim().to_string();
                if spki.is_empty() {
                    win_c.desktop_view.stats_label.set_text("Missing SPKI");
                    return;
                }
                let Some(rt_c) = lazy_async_runtime() else {
                    return;
                };
                let codec = win_c.desktop_view.selected_codec();
                let scale_pct = win_c.desktop_view.selected_scale_percent();

                let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<DesktopWorkerCmd>();
                let (frm_tx, mut frm_rx) =
                    mpsc::unbounded_channel::<Result<DecodedRgbaFrame, String>>();
                *tx_cell.borrow_mut() = Some(cmd_tx);

                win_c
                    .desktop_view
                    .stats_label
                    .set_text("Starting stream...");
                win_c.status_pill.set_text("Desktop Mode · Streaming");

                rt_c.spawn(async move {
                    let cfg_dir = match ConfigStore::default_user_dir() {
                        Ok(d) => d,
                        Err(e) => {
                            let _ = frm_tx.send(Err(e.to_string()));
                            return;
                        }
                    };
                    let id = match IdentityStore::load_or_create_prefer_keyring(&cfg_dir, "client")
                    {
                        Ok(i) => i,
                        Err(e) => {
                            let _ = frm_tx.send(Err(e.to_string()));
                            return;
                        }
                    };
                    let sess = match RemoteClientSession::connect_pinned(addr, &id, &spki).await {
                        Ok(s) => s,
                        Err(e) => {
                            let _ = frm_tx.send(Err(e.to_string()));
                            return;
                        }
                    };
                    let mut stream = match sess.open_desktop_stream(codec, 18, scale_pct).await {
                        Ok(st) => st,
                        Err(e) => {
                            let _ = frm_tx.send(Err(e.to_string()));
                            sess.close().await;
                            return;
                        }
                    };

                    loop {
                        tokio::select! {
                            opt_cmd = cmd_rx.recv() => {
                                match opt_cmd {
                                    Some(DesktopWorkerCmd::Input(ev)) => {
                                        let _ = sess.send_input_event(&ev).await;
                                    }
                                    Some(DesktopWorkerCmd::Clipboard(txt)) => {
                                        let _ = sess.send_clipboard_text(&txt).await;
                                    }
                                    Some(DesktopWorkerCmd::Stop) | None => break,
                                }
                            }
                            opt_frame = stream.next_frame() => {
                                match opt_frame {
                                    Some(frame) => {
                                        if frm_tx.send(Ok(frame)).is_err() {
                                            break;
                                        }
                                    }
                                    None => break,
                                }
                            }
                        }
                    }
                    drop(stream);
                    sess.close().await;
                });

                let dv = win_c.desktop_view.clone();
                let pill_ui = win_c.status_pill.clone();
                glib::MainContext::default().spawn_local(async move {
                    while let Some(ev) = frm_rx.recv().await {
                        match ev {
                            Ok(frame) => dv.render_frame(&frame),
                            Err(err) => {
                                dv.stats_label.set_text(&err);
                                break;
                            }
                        }
                    }
                    pill_ui.set_text("Idle · Event-Driven");
                });
            });
        }

        // 5. File Transfer Upload & Download
        {
            let tv = self.transfer_view.clone();
            self.transfer_view.upload_btn.connect_clicked(move |_| {
                let Ok(addr) = tv.endpoint_entry.text().trim().parse::<SocketAddr>() else {
                    tv.status_label.set_text("Enter a valid target IP:Port");
                    return;
                };
                let Some(rt_c) = lazy_async_runtime() else {
                    return;
                };
                let spki = tv.spki_entry.text().trim().to_string();
                let path_str = tv.local_upload_entry.text().trim().to_string();
                let policy = tv.selected_overwrite_policy();
                let (tx, mut rx) = mpsc::unbounded_channel::<Result<String, String>>();
                tv.progress_bar.set_fraction(0.25);
                tv.progress_bar.set_text(Some("Uploading..."));

                rt_c.spawn(async move {
                    let res = async {
                        let p = Path::new(&path_str);
                        let fname = p
                            .file_name()
                            .and_then(|n| n.to_str())
                            .ok_or_else(|| "Invalid local file path".to_string())?
                            .to_string();
                        let bytes = fs::read(p).map_err(|e| e.to_string())?;
                        let cfg_dir = ConfigStore::default_user_dir().map_err(|e| e.to_string())?;
                        let id = IdentityStore::load_or_create_prefer_keyring(&cfg_dir, "client")
                            .map_err(|e| e.to_string())?;
                        let sess = RemoteClientSession::connect_pinned(addr, &id, &spki)
                            .await
                            .map_err(|e| e.to_string())?;
                        let saved = sess
                            .upload_bytes(&fname, &bytes, policy)
                            .await
                            .map_err(|e| e.to_string());
                        sess.close().await;
                        saved
                    }
                    .await;
                    let _ = tx.send(res);
                });

                let tv_ui = tv.clone();
                glib::MainContext::default().spawn_local(async move {
                    if let Some(res) = rx.recv().await {
                        match res {
                            Ok(saved) => {
                                tv_ui.progress_bar.set_fraction(1.0);
                                tv_ui.progress_bar.set_text(Some("Verified SHA-256"));
                                tv_ui
                                    .status_label
                                    .set_text(&format!("Saved on host as '{saved}'"));
                            }
                            Err(err) => {
                                tv_ui.progress_bar.set_fraction(0.0);
                                tv_ui.progress_bar.set_text(Some("Failed"));
                                tv_ui
                                    .status_label
                                    .set_text(&format!("Upload failed: {err}"));
                            }
                        }
                    }
                });
            });

            let tv_dl = self.transfer_view.clone();
            self.transfer_view.download_btn.connect_clicked(move |_| {
                let Ok(addr) = tv_dl.endpoint_entry.text().trim().parse::<SocketAddr>() else {
                    tv_dl.status_label.set_text("Enter a valid target IP:Port");
                    return;
                };
                let spki = tv_dl.spki_entry.text().trim().to_string();
                let rel = tv_dl.remote_download_entry.text().trim().to_string();
                let dst = tv_dl.local_save_entry.text().trim().to_string();
                if rel.is_empty() || dst.is_empty() {
                    tv_dl
                        .status_label
                        .set_text("Specify both remote relative path and local destination");
                    return;
                }
                let Some(rt_dl) = lazy_async_runtime() else {
                    return;
                };
                let (tx, mut rx) = mpsc::unbounded_channel::<Result<usize, String>>();
                tv_dl.progress_bar.set_fraction(0.25);
                tv_dl.progress_bar.set_text(Some("Downloading..."));

                rt_dl.spawn(async move {
                    let res = async {
                        let cfg_dir = ConfigStore::default_user_dir().map_err(|e| e.to_string())?;
                        let id = IdentityStore::load_or_create_prefer_keyring(&cfg_dir, "client")
                            .map_err(|e| e.to_string())?;
                        let sess = RemoteClientSession::connect_pinned(addr, &id, &spki)
                            .await
                            .map_err(|e| e.to_string())?;
                        let bytes = sess.download_bytes(&rel).await.map_err(|e| e.to_string());
                        sess.close().await;
                        let data = bytes?;
                        let dst_path = Path::new(&dst);
                        let parent = dst_path
                            .parent()
                            .filter(|p| !p.as_os_str().is_empty())
                            .unwrap_or_else(|| Path::new("."));
                        let fname = dst_path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .ok_or_else(|| "Invalid local destination filename".to_string())?;
                        write_regular_file_atomic(parent, fname, &data, 0o600, 0o700)
                            .map_err(|e| e.to_string())?;
                        Ok(data.len())
                    }
                    .await;
                    let _ = tx.send(res);
                });

                let tv_ui = tv_dl.clone();
                glib::MainContext::default().spawn_local(async move {
                    if let Some(res) = rx.recv().await {
                        match res {
                            Ok(n) => {
                                tv_ui.progress_bar.set_fraction(1.0);
                                tv_ui.progress_bar.set_text(Some("Verified SHA-256"));
                                tv_ui
                                    .status_label
                                    .set_text(&format!("Downloaded {n} bytes (SHA-256 verified)"));
                            }
                            Err(err) => {
                                tv_ui.progress_bar.set_fraction(0.0);
                                tv_ui.progress_bar.set_text(Some("Failed"));
                                tv_ui
                                    .status_label
                                    .set_text(&format!("Download failed: {err}"));
                            }
                        }
                    }
                });
            });
        }

        // 5b. Live Device Removal / Revocation (Outbound KnownHostsStore + optional Local Host IPC)
        {
            let win_rev = self.clone();
            self.devices_view.connect_revoke(move |dev_id| {
                let Some(rt_rev) = lazy_async_runtime() else {
                    return;
                };
                let (tx, mut rx) = mpsc::unbounded_channel::<String>();
                let did = dev_id.clone();
                rt_rev.spawn(async move {
                    if let Ok(cfg_dir) = ConfigStore::default_user_dir() {
                        if let Ok(known) = KnownHostsStore::open(cfg_dir) {
                            let _ = known.remove_known_host(&did);
                        }
                    }
                    let _ = send_ipc_command(
                        &default_ipc_socket_path(),
                        &IpcCommand::RevokeDevice {
                            device_id: did.clone(),
                        },
                    )
                    .await;
                    let _ = tx.send(did);
                });
                let wc = win_rev.clone();
                glib::MainContext::default().spawn_local(async move {
                    if let Some(did) = rx.recv().await {
                        wc.devices_view
                            .feedback_label
                            .set_text(&format!("Revoked trust for {did}"));
                        wc.load_persisted_devices();
                    }
                });
            });
        }

        // 6. Settings Local Host IPC Check
        {
            let sv = self.settings_view.clone();
            self.settings_view.query_ipc_btn.connect_clicked(move |_| {
                let Some(rt_c) = lazy_async_runtime() else {
                    return;
                };
                let (tx, mut rx) = mpsc::unbounded_channel::<Result<String, String>>();
                rt_c.spawn(async move {
                    let res = async {
                        let sock = default_ipc_socket_path();
                        match send_ipc_command(&sock, &IpcCommand::GetStatus)
                            .await
                            .map_err(|e| e.to_string())?
                        {
                            IpcResponse::Status {
                                host_device_id,
                                listen_addr,
                                paired_devices,
                                active_sessions,
                            } => Ok(format!(
                                "Host Active: {host_device_id} · Listen {listen_addr} · {paired_devices} paired · {active_sessions} live"
                            )),
                            IpcResponse::Error { message } => Err(message),
                            _ => Err("Unexpected IPC reply".to_string()),
                        }
                    }
                    .await;
                    let _ = tx.send(res);
                });
                let lbl = sv.ipc_status_label.clone();
                glib::MainContext::default().spawn_local(async move {
                    if let Some(res) = rx.recv().await {
                        match res {
                            Ok(msg) => lbl.set_text(&msg),
                            Err(err) => lbl.set_text(&format!("Host daemon inactive ({err})")),
                        }
                    }
                });
            });
        }
    }

    pub fn present(&self) {
        self.window.present();
    }

    pub fn close(&self) {
        self.window.close();
    }

    pub fn gtk_window(&self) -> &gtk4::Window {
        &self.window
    }

    pub fn active_idle_timer_count(&self) -> usize {
        self.idle_timer_count.load(Ordering::SeqCst)
    }

    pub fn set_device_rows(&self, rows: &[DeviceRowModel]) {
        self.devices_view.set_rows(rows);
    }

    pub fn device_row_column_x_offsets(&self) -> Vec<(f32, f32)> {
        self.devices_view.row_column_x_offsets()
    }

    pub fn switch_tab(&self, name: &str) -> bool {
        if self.stack.child_by_name(name).is_none() {
            return false;
        }
        self.stack.set_visible_child_name(name);
        for (id, btn) in &self.nav_buttons {
            if id == name {
                btn.add_css_class("active-tab");
            } else {
                btn.remove_css_class("active-tab");
            }
        }
        true
    }

    pub fn feed_shell_output(&self, bytes: &[u8]) {
        self.shell_view.terminal.feed_bytes(bytes);
    }

    pub fn vte_dimensions(&self) -> (u16, u16) {
        self.shell_view.terminal.dimensions()
    }

    pub fn render_remote_frame(&self, frame: &DecodedRgbaFrame) {
        self.desktop_view.render_frame(frame);
    }

    pub fn desktop_paintable_dimensions(&self) -> Option<(u32, u32)> {
        self.desktop_view.paintable_dimensions()
    }

    pub fn set_light_theme(&self, enabled: bool) {
        if enabled {
            self.window.add_css_class("light-theme");
        } else {
            self.window.remove_css_class("light-theme");
        }
    }

    pub fn is_light_theme(&self) -> bool {
        self.window.has_css_class("light-theme")
    }

    fn start_pairing_ticket_watcher(&self, ttl: Duration) {
        self.ticket_watcher_until.set(Some(Instant::now() + ttl));
        if self.ticket_watcher_running.get() {
            return;
        }
        self.ticket_watcher_running.set(true);
        let win_watch = self.clone();

        glib::timeout_add_local(Duration::from_millis(220), move || {
            let active_deadline = win_watch.ticket_watcher_until.get();
            let expired = !active_deadline.is_some_and(|dl| Instant::now() < dl);
            if expired || !win_watch.window.is_visible() {
                win_watch.ticket_watcher_running.set(false);
                win_watch.ticket_watcher_until.set(None);
                return glib::ControlFlow::Break;
            }

            if let Some(rt) = lazy_async_runtime() {
                let (tx, mut rx) = mpsc::unbounded_channel::<Vec<PendingPairApproval>>();
                let sock = default_ipc_socket_path();
                rt.spawn(async move {
                    if let Ok(IpcResponse::PendingPairings { pending }) =
                        send_ipc_command(&sock, &IpcCommand::ListPendingPairings).await
                    {
                        let _ = tx.send(pending);
                    }
                });
                let ww = win_watch.clone();
                glib::MainContext::default().spawn_local(async move {
                    if let Some(list) = rx.recv().await {
                        for req in list {
                            let is_new = ww
                                .shown_pending_dialogs
                                .borrow_mut()
                                .insert(req.client_device_id.clone());
                            if is_new {
                                ww.present_incoming_pairing_dialog(req);
                            }
                        }
                    }
                });
            }

            glib::ControlFlow::Continue
        });
    }

    fn present_incoming_pairing_dialog(&self, pending: PendingPairApproval) {
        let dlg = gtk4::Window::builder()
            .transient_for(&self.window)
            .modal(true)
            .title("Incoming Pairing Request")
            .default_width(450)
            .build();
        dlg.add_css_class("bdr-root");

        let outer = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
        outer.add_css_class("bdr-card");
        outer.set_margin_top(16);
        outer.set_margin_bottom(16);
        outer.set_margin_start(16);
        outer.set_margin_end(16);

        let hdr = gtk4::Label::new(Some("Approve Incoming Device Pairing"));
        hdr.add_css_class("bdr-section-title");
        hdr.set_xalign(0.0);

        let info = gtk4::Label::new(Some(&format!(
            "Device: {} ({})\nID: {} · Peer: {}",
            pending.client_name, pending.client_os, pending.client_device_id, pending.peer_addr
        )));
        info.add_css_class("bdr-row-title");
        info.set_xalign(0.0);
        info.set_wrap(true);

        let sas_lbl = gtk4::Label::new(Some(&format!(
            "SAS Verification Code: {}",
            pending.sas_6char
        )));
        sas_lbl.add_css_class("bdr-code-pill");
        sas_lbl.set_xalign(0.5);

        let perm_hdr = gtk4::Label::new(Some("Permissions to grant:"));
        perm_hdr.add_css_class("bdr-muted");
        perm_hdr.set_xalign(0.0);

        let cb_shell = gtk4::CheckButton::with_label("Remote Shell Terminal (PTY)");
        cb_shell.set_active(true);
        let cb_view = gtk4::CheckButton::with_label("Desktop Screen Stream");
        cb_view.set_active(true);
        let cb_input = gtk4::CheckButton::with_label("Remote Mouse & Keyboard Input");
        cb_input.set_active(true);
        let cb_fread = gtk4::CheckButton::with_label("File Transfer Download (Read)");
        cb_fread.set_active(true);
        let cb_fwrite = gtk4::CheckButton::with_label("File Transfer Upload (Write)");
        cb_fwrite.set_active(true);
        let cb_clip = gtk4::CheckButton::with_label("Clipboard Sync");
        cb_clip.set_active(true);

        let btn_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        btn_row.set_halign(gtk4::Align::End);

        let decline_btn = gtk4::Button::with_label("Decline");
        decline_btn.add_css_class("bdr-btn-danger");

        let approve_btn = gtk4::Button::with_label("Approve & Trust");
        approve_btn.add_css_class("bdr-btn-primary");
        dlg.set_default_widget(Some(&approve_btn));

        let decided = Rc::new(Cell::new(false));

        {
            let dev_id = pending.client_device_id.clone();
            let dev_name = pending.client_name.clone();
            let win_d = self.clone();
            let dlg_d = dlg.clone();
            let dec_flag = Rc::clone(&decided);
            decline_btn.connect_clicked(move |_| {
                dec_flag.set(true);
                let sock = default_ipc_socket_path();
                if let Some(rt) = lazy_async_runtime() {
                    let id_c = dev_id.clone();
                    rt.spawn(async move {
                        let _ = send_ipc_command(
                            &sock,
                            &IpcCommand::DecidePairing {
                                client_device_id: id_c,
                                approve: false,
                                permissions_bits: 0,
                            },
                        )
                        .await;
                    });
                }
                win_d.shown_pending_dialogs.borrow_mut().remove(&dev_id);
                win_d.ticket_watcher_until.set(None);
                win_d.devices_view.ticket_label.set_text("---- · ----");
                win_d
                    .devices_view
                    .feedback_label
                    .set_text(&format!("Declined pairing from '{dev_name}'"));
                dlg_d.close();
            });
        }

        {
            let dev_id = pending.client_device_id.clone();
            let dev_name = pending.client_name.clone();
            let sas = pending.sas_6char.clone();
            let win_a = self.clone();
            let dlg_a = dlg.clone();
            let dec_flag = Rc::clone(&decided);
            let c1 = cb_shell.clone();
            let c2 = cb_view.clone();
            let c3 = cb_input.clone();
            let c4 = cb_fread.clone();
            let c5 = cb_fwrite.clone();
            let c6 = cb_clip.clone();
            approve_btn.connect_clicked(move |_| {
                dec_flag.set(true);
                let mut mask = PermissionsMask::empty();
                if c1.is_active() {
                    mask |= PermissionsMask::SHELL;
                }
                if c2.is_active() {
                    mask |= PermissionsMask::DESKTOP_VIEW;
                }
                if c3.is_active() {
                    mask |= PermissionsMask::DESKTOP_INPUT;
                }
                if c4.is_active() {
                    mask |= PermissionsMask::FILE_READ;
                }
                if c5.is_active() {
                    mask |= PermissionsMask::FILE_WRITE;
                }
                if c6.is_active() {
                    mask |= PermissionsMask::CLIPBOARD;
                }
                if mask.is_empty() {
                    mask = PermissionsMask::SHELL;
                }

                let bits = mask.bits();
                let sock = default_ipc_socket_path();
                let (tx, mut rx) = mpsc::unbounded_channel::<()>();
                if let Some(rt) = lazy_async_runtime() {
                    let id_c = dev_id.clone();
                    rt.spawn(async move {
                        let _ = send_ipc_command(
                            &sock,
                            &IpcCommand::DecidePairing {
                                client_device_id: id_c,
                                approve: true,
                                permissions_bits: bits,
                            },
                        )
                        .await;
                        let _ = tx.send(());
                    });
                }

                win_a.shown_pending_dialogs.borrow_mut().remove(&dev_id);
                win_a.ticket_watcher_until.set(None);
                win_a.devices_view.ticket_label.set_text("---- · ----");
                win_a
                    .devices_view
                    .feedback_label
                    .set_text(&format!("Approved '{dev_name}' (SAS {sas})"));
                let wa_refresh = win_a.clone();
                glib::MainContext::default().spawn_local(async move {
                    let _ = rx.recv().await;
                    wa_refresh.load_persisted_devices();
                });
                dlg_a.close();
            });
        }

        {
            let dev_id = pending.client_device_id;
            let win_cl = self.clone();
            let dec_flag = decided;
            dlg.connect_close_request(move |_| {
                if !dec_flag.get() {
                    let sock = default_ipc_socket_path();
                    if let Some(rt) = lazy_async_runtime() {
                        let id_c = dev_id.clone();
                        rt.spawn(async move {
                            let _ = send_ipc_command(
                                &sock,
                                &IpcCommand::DecidePairing {
                                    client_device_id: id_c,
                                    approve: false,
                                    permissions_bits: 0,
                                },
                            )
                            .await;
                        });
                    }
                    win_cl.shown_pending_dialogs.borrow_mut().remove(&dev_id);
                }
                glib::Propagation::Proceed
            });
        }

        btn_row.append(&decline_btn);
        btn_row.append(&approve_btn);

        outer.append(&hdr);
        outer.append(&info);
        outer.append(&sas_lbl);
        outer.append(&perm_hdr);
        outer.append(&cb_shell);
        outer.append(&cb_view);
        outer.append(&cb_input);
        outer.append(&cb_fread);
        outer.append(&cb_fwrite);
        outer.append(&cb_clip);
        outer.append(&btn_row);

        dlg.set_child(Some(&outer));
        dlg.present();
    }
}
