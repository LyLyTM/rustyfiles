//! Cloud storage (Settings > Cloud, the sidebar's Cloud section and the bucket pane):
//! S3-compatible connections — AWS S3, Cloudflare R2, MinIO / self-hosted S3 and Google
//! Cloud Storage through its S3 interoperability — over the `rf-cloud` core.
//!
//! Profiles live in `cloud.toml` next to the settings file. A profile names the
//! environment variables that hold its keys; the secret values themselves are never
//! typed into, or saved by, this page. Every network call runs on a background thread
//! (`rf_cloud::spawn_job`); the window only polls the result.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::*;
use rf_cloud::{Client, Config, Profile, Provider};
use rf_core::history::Location;
use rf_ui::{FluentBuilder as _, Icon, IconName as L, h_flex, tokens::icon, v_flex};

use crate::prompt::{Body, Button, Kind, text_box};
use crate::t;
use crate::theme::{self, Palette};

/// Where the profiles are kept: beside `settings.toml`, so a portable copy and a test
/// copy (`RUSTYFILES_CONFIG_DIR`) keep their own connections.
pub fn profiles_path() -> Option<PathBuf> {
    crate::settings::app_dir().map(|d| d.join("cloud.toml"))
}

/// The profiles as last read (the sidebar and the Settings page draw from this; it is
/// re-read when the page is shown and after every change made here).
struct Store {
    config: Config,
    /// Why the file could not be read, when it exists but does not parse.
    problem: Option<String>,
    /// The last Test connection result per profile name.
    tested: HashMap<String, Result<String, String>>,
    /// Profiles with a test running now.
    testing: Vec<String>,
}
impl Global for Store {}

fn store(cx: &mut App) -> &mut Store {
    if !cx.has_global::<Store>() {
        let (config, problem) = read_profiles();
        cx.set_global(Store { config, problem, tested: HashMap::new(), testing: Vec::new() });
    }
    cx.global_mut::<Store>()
}

fn read_profiles() -> (Config, Option<String>) {
    let Some(path) = profiles_path() else { return (Config::default(), None) };
    if !path.exists() {
        return (Config::default(), None);
    }
    match Config::load(&path) {
        Ok(cfg) => (cfg, None),
        Err(e) => (Config::default(), Some(e.to_string())),
    }
}

/// Re-read `cloud.toml` (the user may have edited it by hand).
pub fn reload(cx: &mut App) {
    let (config, problem) = read_profiles();
    let s = store(cx);
    s.config = config;
    s.problem = problem;
}

/// The connections for the sidebar, in file order.
pub fn profiles(cx: &mut App) -> Vec<Profile> {
    store(cx).config.profile.clone()
}

fn save(cx: &mut App) -> Result<(), String> {
    let path = profiles_path().ok_or_else(|| t!("The settings folder was not found.").to_string())?;
    store(cx).config.save(&path).map_err(|e| e.to_string())?;
    store(cx).problem = None;
    Ok(())
}

fn profile_named(cx: &mut App, name: &str) -> Option<Profile> {
    store(cx).config.get(name).cloned()
}

/// One row of the bucket pane: a common prefix as a folder, or an object.
#[derive(Debug, Clone, PartialEq)]
pub struct CloudEntry {
    pub name: String,
    /// The full object key, or the prefix (ending with `/`) for a folder.
    pub key: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<String>,
}

/// The rows under `prefix` from one ListObjectsV2 page (delimiter `/`): folders first,
/// then objects, each by name. The prefix's own placeholder object is not a row.
pub fn entries_from_page(page: &rf_cloud::xml::ListPage, prefix: &str) -> Vec<CloudEntry> {
    let mut out: Vec<CloudEntry> = Vec::new();
    for cp in &page.common_prefixes {
        let name = cp.strip_prefix(prefix).unwrap_or(cp).trim_end_matches('/');
        if !name.is_empty() {
            out.push(CloudEntry { name: name.to_string(), key: cp.clone(), is_dir: true, size: 0, modified: None });
        }
    }
    for o in &page.objects {
        if o.key == prefix {
            continue;
        }
        let name = o.key.strip_prefix(prefix).unwrap_or(&o.key);
        if name.is_empty() || name.contains('/') {
            continue;
        }
        out.push(CloudEntry { name: name.to_string(), key: o.key.clone(), is_dir: false, size: o.size, modified: o.last_modified.clone() });
    }
    out.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    out.dedup_by(|a, b| a.key == b.key);
    out
}

/// The breadcrumb trail of a prefix: (label, prefix) from the bucket root down.
pub fn crumbs(profile: &str, prefix: &str) -> Vec<(String, String)> {
    let mut out = vec![(profile.to_string(), String::new())];
    let mut at = String::new();
    for part in prefix.split('/').filter(|p| !p.is_empty()) {
        at.push_str(part);
        at.push('/');
        out.push((part.to_string(), at.clone()));
    }
    out
}

// ---------------------------------------------------------------- Settings page

/// Settings > Cloud: the connections, and adding, editing, removing and testing them.
pub fn page(p: &Palette, cx: &mut App) -> Vec<AnyElement> {
    use crate::settings_view::{button, card, section};
    reload(cx);
    let (profiles, problem) = {
        let s = store(cx);
        (s.config.profile.clone(), s.problem.clone())
    };
    let mut v: Vec<AnyElement> = Vec::new();
    v.push(card(
        p,
        L::Cloud,
        t!("Cloud connections"),
        Some(t!("S3-compatible storage: AWS S3, Cloudflare R2, MinIO or another self-hosted S3, and Google Cloud Storage through its S3 interoperability. A connection names the environment variables that hold its keys; the secret values are never saved here.")),
        button("cloud-add", p, t!("Add connection…"), |window, cx| edit_profile(None, window, cx)),
    ));
    if let Some(problem) = problem {
        v.push(card(p, L::TriangleAlert, t!("cloud.toml could not be read"), Some(problem.as_str()), div().into_any_element()));
    }
    if profiles.is_empty() {
        v.push(card(
            p,
            L::Cloud,
            t!("No connections yet"),
            Some(t!("Add one, set its key environment variables, then open it from the sidebar's Cloud section.")),
            div().into_any_element(),
        ));
        return v;
    }
    v.push(section(p, t!("Connections")));
    for (ix, profile) in profiles.into_iter().enumerate() {
        let name = profile.name.clone();
        let desc = format!(
            "{} · {}{}",
            profile.provider.label(),
            profile.bucket.as_deref().map(|b| format!("{b} · ")).unwrap_or_default(),
            profile.endpoint().unwrap_or_default()
        );
        let status = {
            let s = store(cx);
            if s.testing.contains(&name) {
                Some(t!("Testing…").to_string())
            } else {
                s.tested.get(&name).map(|r| match r {
                    Ok(msg) => msg.clone(),
                    Err(e) => e.clone(),
                })
            }
        };
        let (edit_name, test_name, remove_name) = (name.clone(), name.clone(), name.clone());
        let controls = h_flex()
            .gap_2()
            .child(button(("cloud-test", ix), p, t!("Test"), move |_, cx| test_profile(&test_name, cx)))
            .child(button(("cloud-edit", ix), p, t!("Edit…"), move |window, cx| edit_profile(Some(&edit_name), window, cx)))
            .child(button(("cloud-remove", ix), p, t!("Remove"), move |window, cx| remove_profile(&remove_name, window, cx)))
            .into_any_element();
        let desc = match status {
            Some(status) => format!("{desc}\n{status}"),
            None => desc,
        };
        v.push(card(p, L::Cloud, &name, Some(desc.as_str()), controls));
    }
    v
}

/// Test connection: list the buckets (or the profile's bucket root) in the background.
fn test_profile(name: &str, cx: &mut App) {
    let Some(profile) = profile_named(cx, name) else { return };
    {
        let s = store(cx);
        if s.testing.contains(&name.to_string()) {
            return;
        }
        s.testing.push(name.to_string());
    }
    let rx = rf_cloud::spawn_job(move || {
        let client = Client::new(profile)?;
        match client.profile().bucket.clone() {
            Some(bucket) => {
                let page = client.list_objects_page(Some(&bucket), "", Some("/"), None, 1)?;
                Ok(format!("{} ({})", t!("Connected"), bucket).replace("{count}", &page.objects.len().to_string()))
            }
            None => {
                let buckets = client.list_buckets()?;
                Ok(format!("{}: {} bucket(s)", t!("Connected"), buckets.len()))
            }
        }
    });
    let name = name.to_string();
    cx.spawn(async move |cx| {
        let result = cx.background_spawn(async move { rx.recv() }).await;
        let _ = cx.update(|cx| {
            let s = store(cx);
            s.testing.retain(|n| n != &name);
            let result = match result {
                Ok(Ok(msg)) => Ok(msg),
                Ok(Err(e)) => Err(e.to_string()),
                Err(_) => Err(t!("The test did not finish.").to_string()),
            };
            s.tested.insert(name, result);
            cx.refresh_windows();
        });
    })
    .detach();
    cx.refresh_windows();
}

fn remove_profile(name: &str, window: &mut Window, cx: &mut App) {
    let name = name.to_string();
    let title = t!("Remove this connection?");
    let msg = format!("{} — {}", name, t!("Only the profile is removed; nothing in the bucket is touched."));
    let ok = Button::new(t!("Remove"), Kind::Danger, move |_, _, cx| {
        store(cx).config.profile.retain(|p| p.name != name);
        save(cx)
    });
    crate::prompt::show(title, Some(msg), None, vec![ok, Button::cancel()], window, cx);
}

/// The add/edit form's fields, in Tab order.
struct ProfileForm {
    fields: Vec<Entity<rf_ui::input::InputState>>,
    provider: Rc<std::cell::Cell<usize>>,
    _subs: Vec<Subscription>,
}

/// Field labels, in the form's order (the provider is picked above them).
const FIELD_LABELS: [&str; 7] = [
    "Name",
    "Endpoint (blank for AWS / Google)",
    "Region",
    "Bucket",
    "Access key environment variable",
    "Secret key environment variable",
    "Session token environment variable (optional)",
];

impl ProfileForm {
    fn new(existing: Option<&Profile>, submit: Rc<dyn Fn(&mut Window, &mut App)>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let values: Vec<String> = match existing {
            Some(p) => vec![
                p.name.clone(),
                p.endpoint.clone().unwrap_or_default(),
                p.region.clone().unwrap_or_default(),
                p.bucket.clone().unwrap_or_default(),
                p.access_key_env.clone(),
                p.secret_key_env.clone(),
                p.session_token_env.clone().unwrap_or_default(),
            ],
            None => vec![
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                "AWS_ACCESS_KEY_ID".into(),
                "AWS_SECRET_ACCESS_KEY".into(),
                String::new(),
            ],
        };
        let fields: Vec<_> = values
            .into_iter()
            .enumerate()
            .map(|(i, value)| {
                cx.new(|cx| {
                    let mut state = rf_ui::input::InputState::new(window, cx).placeholder(crate::i18n::t(FIELD_LABELS[i]));
                    state.set_value(&value, window, cx);
                    state
                })
            })
            .collect();
        let subs = fields
            .iter()
            .map(|i| {
                let submit = submit.clone();
                cx.subscribe_in(i, window, move |this: &mut ProfileForm, input, ev: &rf_ui::input::InputEvent, window, cx| {
                    if let rf_ui::input::InputEvent::PressEnter { .. } = ev {
                        match this.fields.iter().position(|f| f == input).and_then(|at| this.fields.get(at + 1)) {
                            Some(next) => next.update(cx, |s, cx| s.focus(window, cx)),
                            None => submit(window, cx),
                        }
                    }
                })
            })
            .collect();
        let provider = existing.map_or(0, |p| Provider::ALL.iter().position(|x| *x == p.provider).unwrap_or(0));
        Self { fields, provider: Rc::new(std::cell::Cell::new(provider)), _subs: subs }
    }

    fn at(&self, window: &Window, cx: &App) -> Option<usize> {
        self.fields.iter().position(|i| i.read(cx).focus_handle(cx).is_focused(window))
    }
    fn enter(&self, first: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = if first { self.fields.first() } else { self.fields.last() } {
            i.update(cx, |s, cx| s.focus(window, cx));
        }
    }
    fn tab(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        match self.at(window, cx).and_then(|i| i.checked_add_signed(step)).and_then(|i| self.fields.get(i)) {
            Some(i) => i.update(cx, |s, cx| s.focus(window, cx)),
            None => cx.propagate(),
        }
    }
    fn values(&self, cx: &App) -> Vec<String> {
        self.fields.iter().map(|f| f.read(cx).value().trim().to_string()).collect()
    }
}

impl Render for ProfileForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::for_window(window);
        let at = self.at(window, cx);
        let provider = self.provider.clone();
        let mut col = v_flex()
            .id("cloud-profile-form")
            .gap_2()
            .on_action(cx.listener(|this, _: &crate::actions::DialogNext, window, cx| this.tab(1, window, cx)))
            .on_action(cx.listener(|this, _: &crate::actions::DialogPrev, window, cx| this.tab(-1, window, cx)));
        // the provider, as one row of choices
        let mut row = h_flex().gap_1().flex_wrap();
        for (i, prov) in Provider::ALL.iter().enumerate() {
            let chosen = provider.get() == i;
            let cell = provider.clone();
            row = row.child(
                div()
                    .id(("cloud-provider", i))
                    .px_2()
                    .py_1()
                    .rounded(theme::RADIUS_SM)
                    .border_1()
                    .border_color(if chosen { p.accent } else { p.border })
                    .bg(if chosen { p.selection } else { p.hover })
                    .text_sm()
                    .cursor_pointer()
                    .child(prov.label())
                    .on_click(move |_, _, cx| {
                        cell.set(i);
                        cx.refresh_windows();
                    }),
            );
        }
        col = col.child(row);
        for (i, f) in self.fields.iter().enumerate() {
            col = col.child(div().text_xs().text_color(p.text_secondary).child(crate::i18n::t(FIELD_LABELS[i])));
            col = col.child(text_box(f, false, None, if at == Some(i) { p.accent } else { p.border }, &p));
        }
        col
    }
}

/// A profile from the form's values; `Err` is shown in the dialog.
pub fn profile_from_values(provider: Provider, values: &[String]) -> Result<Profile, String> {
    let get = |i: usize| values.get(i).map(|v| v.trim().to_string()).unwrap_or_default();
    let opt = |i: usize| {
        let v = get(i);
        (!v.is_empty()).then_some(v)
    };
    let profile = Profile {
        name: get(0),
        provider,
        endpoint: opt(1),
        region: opt(2),
        bucket: opt(3),
        path_style: None,
        access_key_env: get(4),
        secret_key_env: get(5),
        session_token_env: opt(6),
    };
    profile.validate().map_err(|e| e.to_string())?;
    Ok(profile)
}

fn edit_profile(existing_name: Option<&str>, window: &mut Window, cx: &mut App) {
    let existing = existing_name.and_then(|name| profile_named(cx, name));
    let form: Rc<RefCell<Option<Entity<ProfileForm>>>> = Rc::default();
    let made = form.clone();
    let body: crate::prompt::MakeBody = Box::new(move |submit, window, cx| {
        let view = cx.new(|cx| ProfileForm::new(existing.as_ref(), submit, window, cx));
        *made.borrow_mut() = Some(view.clone());
        let (keys, enter) = (view.clone(), view.clone());
        Body {
            view: view.into(),
            has_keys: Rc::new(move |window: &Window, cx: &App| keys.read(cx).at(window, cx).is_some()),
            enter: Rc::new(move |first: bool, window: &mut Window, cx: &mut App| enter.update(cx, |f, cx| f.enter(first, window, cx))),
        }
    });
    let old_name = existing_name.map(str::to_string);
    let ok = Button::new(t!("Save"), Kind::Primary, move |_, _, cx| {
        let Some(form) = form.borrow().clone() else { return Err(String::new()) };
        let (provider, values) = {
            let f = form.read(cx);
            (Provider::ALL[f.provider.get()], f.values(cx))
        };
        let profile = profile_from_values(provider, &values)?;
        {
            let s = store(cx);
            if s.config.profile.iter().any(|p| p.name == profile.name && Some(&p.name) != old_name.as_ref()) {
                return Err(format!("{}: {}", t!("A connection with this name already exists"), profile.name));
            }
            match old_name.as_ref().and_then(|old| s.config.profile.iter_mut().find(|p| &p.name == old)) {
                Some(slot) => *slot = profile,
                None => s.config.profile.push(profile),
            }
        }
        save(cx)?;
        cx.refresh_windows();
        Ok(())
    });
    let title = if existing_name.is_some() { t!("Edit connection") } else { t!("Add connection") };
    let msg = t!("The keys themselves are not entered or saved here: name the environment variables that hold them, and set those variables before starting rustyfiles.");
    crate::prompt::show_form(title, Some(msg.to_string()), body, vec![ok, Button::cancel()], window, cx);
}

// ---------------------------------------------------------------- bucket pane

pub enum CloudEvent {
    /// Open this place in the tab (a folder of the bucket, or up).
    Navigate(Location),
}
impl EventEmitter<CloudEvent> for CloudView {}

enum Load {
    Loading,
    Ready(Vec<CloudEntry>),
    Failed(String),
}

/// One tab's bucket pane: the objects under a prefix, as folders and files.
pub struct CloudView {
    profile: String,
    prefix: String,
    load: Load,
    selected: Option<String>,
    /// The last action's result, shown under the toolbar.
    status: Option<String>,
    busy: bool,
    generation: u64,
}

impl CloudView {
    pub fn new(profile: String, prefix: String, cx: &mut Context<Self>) -> Self {
        let mut view = Self { profile, prefix, load: Load::Loading, selected: None, status: None, busy: false, generation: 0 };
        view.reload(cx);
        view
    }
    pub fn place(&self) -> (String, String) {
        (self.profile.clone(), self.prefix.clone())
    }
    pub fn go(&mut self, profile: String, prefix: String, cx: &mut Context<Self>) {
        self.profile = profile;
        self.prefix = prefix;
        self.selected = None;
        self.status = None;
        self.reload(cx);
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.load = Load::Loading;
        self.generation += 1;
        let generation = self.generation;
        let (name, prefix) = (self.profile.clone(), self.prefix.clone());
        let profile = profile_named(cx, &name);
        let rx = rf_cloud::spawn_job(move || {
            let profile = profile.ok_or_else(|| rf_cloud::Error::Config(format!("no connection named '{name}'")))?;
            let client = Client::new(profile)?;
            let mut entries = Vec::new();
            let mut token: Option<String> = None;
            loop {
                let page = client.list_objects_page(None, &prefix, Some("/"), token.as_deref(), 1000)?;
                entries.extend(entries_from_page(&page, &prefix));
                if page.is_truncated {
                    token = page.next_continuation_token.clone();
                    if token.is_none() {
                        break;
                    }
                } else {
                    break;
                }
            }
            entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
            entries.dedup_by(|a, b| a.key == b.key);
            Ok(entries)
        });
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { rx.recv() }).await;
            let _ = this.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                view.load = match result {
                    Ok(Ok(entries)) => Load::Ready(entries),
                    Ok(Err(e)) => Load::Failed(e.to_string()),
                    Err(_) => Load::Failed(t!("The listing did not finish.").to_string()),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Run one file operation in the background; `done` is its status line.
    fn run<F>(&mut self, job: F, cx: &mut Context<Self>)
    where
        F: FnOnce(&Client) -> rf_cloud::Result<String> + Send + 'static,
    {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status = Some(t!("Working…").to_string());
        let name = self.profile.clone();
        let profile = profile_named(cx, &name);
        let rx = rf_cloud::spawn_job(move || {
            let profile = profile.ok_or_else(|| rf_cloud::Error::Config(format!("no connection named '{name}'")))?;
            let client = Client::new(profile)?;
            job(&client)
        });
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { rx.recv() }).await;
            let _ = this.update(cx, |view, cx| {
                view.busy = false;
                view.status = Some(match result {
                    Ok(Ok(msg)) => msg,
                    Ok(Err(e)) => e.to_string(),
                    Err(_) => t!("The operation did not finish.").to_string(),
                });
                view.reload(cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn selected_entry(&self) -> Option<CloudEntry> {
        let Load::Ready(entries) = &self.load else { return None };
        entries.iter().find(|e| Some(&e.key) == self.selected.as_ref()).cloned()
    }

    fn download_selected(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.selected_entry().filter(|e| !e.is_dir) else { return };
        let dir = dirs::download_dir().or_else(dirs::home_dir).unwrap_or_default();
        let dest = dir.join(&entry.name);
        let key = entry.key.clone();
        self.run(
            move |client| {
                let bytes = client.download_file(None, &key, &dest)?;
                Ok(format!("{} {} ({} {})", t!("Downloaded"), dest.display(), bytes, t!("bytes")))
            },
            cx,
        );
    }

    fn upload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (tx, rx) = futures::channel::oneshot::channel::<Option<PathBuf>>();
        let title = t!("Choose a file to upload");
        rf_win::sta::run(move |owner| {
            let _ = tx.send(rf_win::dialogs::pick(owner, title, rf_win::dialogs::Pick::File { filters: &[] }));
        });
        let prefix = self.prefix.clone();
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Some(path)) = rx.await {
                let _ = this.update_in(cx, |view, _window, cx| {
                    let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else { return };
                    let key = format!("{prefix}{name}");
                    view.run(
                        move |client| {
                            client.upload_file(None, &key, &path)?;
                            Ok(format!("{} {key}", t!("Uploaded")))
                        },
                        cx,
                    );
                });
            }
        })
        .detach();
    }

    fn delete_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.selected_entry().filter(|e| !e.is_dir) else { return };
        let view = cx.entity().downgrade();
        let key = entry.key.clone();
        let msg = format!("{} — {}", entry.name, t!("The object is deleted from the bucket. This cannot be undone."));
        let ok = Button::new(t!("Delete"), Kind::Danger, move |_, _, cx| {
            let key = key.clone();
            let _ = view.update(cx, |view, cx| {
                view.run(
                    move |client| {
                        client.delete_object(None, &key)?;
                        Ok(format!("{} {key}", t!("Deleted")))
                    },
                    cx,
                );
            });
            Ok(())
        });
        crate::prompt::show(t!("Delete this object?"), Some(msg), None, vec![ok, Button::cancel()], window, cx);
    }

    fn copy_link(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.selected_entry().filter(|e| !e.is_dir) else { return };
        let name = self.profile.clone();
        let Some(profile) = profile_named(cx, &name) else { return };
        // presigning is local signing only, no network: it may run here
        match Client::new(profile).and_then(|c| c.presign("GET", None, &entry.key, 3600)) {
            Ok(url) => {
                cx.write_to_clipboard(ClipboardItem::new_string(url));
                self.status = Some(t!("Presigned link copied (valid for one hour).").to_string());
            }
            Err(e) => self.status = Some(e.to_string()),
        }
        cx.notify();
    }
}

impl Render for CloudView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::for_window(window);
        let crumbs = crumbs(&self.profile, &self.prefix);
        let mut bar = h_flex().gap_1().items_center().px_3().py_2();
        for (i, (label, prefix)) in crumbs.into_iter().enumerate() {
            if i > 0 {
                bar = bar.child(div().text_color(p.text_secondary).child("›"));
            }
            let profile = self.profile.clone();
            bar = bar.child(
                div()
                    .id(("cloud-crumb", i))
                    .px_2()
                    .py_1()
                    .rounded(theme::RADIUS_SM)
                    .cursor_pointer()
                    .hover(|d| d.bg(p.hover))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.go(profile.clone(), prefix.clone(), cx);
                        cx.emit(CloudEvent::Navigate(Location::Cloud { profile: profile.clone(), prefix: prefix.clone() }));
                    })),
            );
        }
        let has_file = self.selected_entry().is_some_and(|e| !e.is_dir);
        let tool = |id: &'static str, label: String, enabled: bool| {
            div()
                .id(id)
                .px_3()
                .py_1()
                .rounded(theme::RADIUS_SM)
                .border_1()
                .border_color(p.border)
                .bg(p.hover)
                .text_sm()
                .when(enabled, |d| d.cursor_pointer())
                .when(!enabled, |d| d.opacity(0.45))
                .child(label)
        };
        bar = bar
            .child(div().flex_1())
            .child(tool("cloud-refresh", t!("Refresh").to_string(), !self.busy).on_click(cx.listener(|this, _, _, cx| this.reload(cx))))
            .child(tool("cloud-upload", t!("Upload…").to_string(), !self.busy).on_click(cx.listener(|this, _, window, cx| this.upload(window, cx))))
            .child(tool("cloud-download", t!("Download").to_string(), has_file && !self.busy).on_click(cx.listener(|this, _, _, cx| this.download_selected(cx))))
            .child(tool("cloud-link", t!("Copy link").to_string(), has_file).on_click(cx.listener(|this, _, _, cx| this.copy_link(cx))))
            .child(tool("cloud-delete", t!("Delete").to_string(), has_file && !self.busy).on_click(cx.listener(|this, _, window, cx| this.delete_selected(window, cx))));

        let mut col = v_flex().size_full().child(bar);
        if let Some(status) = &self.status {
            col = col.child(div().px_3().pb_1().text_sm().text_color(p.text_secondary).child(status.clone()));
        }
        match &self.load {
            Load::Loading => {
                col = col.child(div().px_3().py_2().text_color(p.text_secondary).child(t!("Loading…")));
            }
            Load::Failed(e) => {
                col = col.child(div().px_3().py_2().text_color(p.text_secondary).child(e.clone()));
            }
            Load::Ready(entries) if entries.is_empty() => {
                col = col.child(div().px_3().py_2().text_color(p.text_secondary).child(t!("This folder is empty.")));
            }
            Load::Ready(entries) => {
                let mut list = v_flex().id("cloud-list").flex_1().min_h_0().overflow_y_scroll().px_2();
                for (i, entry) in entries.iter().enumerate() {
                    let selected = self.selected.as_deref() == Some(entry.key.as_str());
                    let (key, is_dir, profile) = (entry.key.clone(), entry.is_dir, self.profile.clone());
                    let size = if entry.is_dir { String::new() } else { rf_core::format::size(entry.size) };
                    list = list.child(
                        h_flex()
                            .id(("cloud-entry", i))
                            .gap_2()
                            .items_center()
                            .px_2()
                            .py_1()
                            .rounded(theme::RADIUS_SM)
                            .cursor_pointer()
                            .when(selected, |d| d.bg(p.selection))
                            .hover(|d| d.bg(p.hover))
                            .child(Icon::new(if entry.is_dir { L::Folder } else { L::File }).size(icon::MD).text_color(p.accent))
                            .child(div().flex_1().child(entry.name.clone()))
                            .child(div().text_sm().text_color(p.text_secondary).child(size))
                            .child(div().text_sm().text_color(p.text_secondary).child(entry.modified.clone().unwrap_or_default()))
                            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                                this.selected = Some(key.clone());
                                if is_dir && ev.click_count() >= 2 {
                                    this.go(profile.clone(), key.clone(), cx);
                                    cx.emit(CloudEvent::Navigate(Location::Cloud { profile: profile.clone(), prefix: key.clone() }));
                                }
                                cx.notify();
                            })),
                    );
                }
                col = col.child(list);
            }
        }
        col
    }
}

#[cfg(test)]
mod tests {
    use super::{crumbs, entries_from_page, profile_from_values};
    use rf_cloud::xml::{ListPage, ObjectEntry};
    use rf_cloud::Provider;

    fn obj(key: &str, size: u64) -> ObjectEntry {
        ObjectEntry { key: key.into(), size, etag: None, last_modified: None, storage_class: None }
    }

    #[test]
    fn page_maps_to_folders_then_files() {
        let page = ListPage {
            objects: vec![obj("photos/", 0), obj("photos/b.jpg", 2), obj("photos/a.jpg", 1), obj("photos/sub/c.jpg", 3)],
            common_prefixes: vec!["photos/sub/".into()],
            is_truncated: false,
            next_continuation_token: None,
        };
        let entries = entries_from_page(&page, "photos/");
        assert!(entries.len() == 3);
        assert!(entries[0].name == "sub" && entries[0].is_dir && entries[0].key == "photos/sub/");
        assert!(entries[1].name == "a.jpg" && !entries[1].is_dir);
        assert!(entries[2].name == "b.jpg" && !entries[2].is_dir);
    }

    #[test]
    fn crumbs_walk_the_prefix() {
        let trail = crumbs("r2", "a/b/");
        assert!(trail.len() == 3);
        assert!(trail[0].0 == "r2" && trail[0].1.is_empty());
        assert!(trail[1].0 == "a" && trail[1].1 == "a/");
        assert!(trail[2].0 == "b" && trail[2].1 == "a/b/");
        assert!(crumbs("r2", "").len() == 1);
    }

    #[test]
    fn form_values_make_a_valid_profile_or_say_why_not() {
        let values: Vec<String> = ["home", "http://192.168.1.10:9000", "", "files", "MINIO_ACCESS_KEY", "MINIO_SECRET_KEY", ""]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let profile = profile_from_values(Provider::Minio, &values).unwrap();
        assert!(profile.bucket.as_deref() == Some("files"));
        assert!(profile.region() == "us-east-1");
        let mut bad = values.clone();
        bad[1].clear();
        assert!(profile_from_values(Provider::Minio, &bad).is_err());
        let mut bad = values;
        bad[5] = "the actual secret!".into();
        assert!(profile_from_values(Provider::Minio, &bad).is_err());
    }
}
