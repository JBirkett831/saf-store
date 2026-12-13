//! The window: the event loop, input, and a worker thread that runs
//! package jobs one at a time and posts what happened back to the loop.

use std::{
    process::{Command, Stdio},
    sync::mpsc::{self, Sender},
    time::Instant,
};

use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    keyboard::{Key, ModifiersState, NamedKey},
    platform::wayland::WindowAttributesExtWayland,
    window::{UserAttentionType, Window, WindowId},
};

use crate::{
    catalog::App as StoreApp,
    pk::{Packages, PkError, Step},
    render::{Renderer, gpu::Gpu},
    scene::{Scene, hit},
    single,
    store::{Act, Job, Store, TITLE, desktop_file},
    view::{Look, build},
};

/// The window's id, as its launcher is named (`saf-store.desktop`).
pub const APP_ID: &str = "saf-store";
const SIZE: (f64, f64) = (560.0, 700.0);
const LINE: f32 = 40.0;

#[derive(Debug)]
pub enum Ev {
    Listed(Result<(Vec<StoreApp>, bool), PkError>),
    Step(String, Step),
    Done(String, Result<(), PkError>),
    /// A second start: come forward.
    Show,
}

/// Run jobs on their own thread, in order; what happens goes to `proxy`.
fn worker(pk: Result<Box<dyn Packages>, PkError>, proxy: EventLoopProxy<Ev>) -> Sender<Job> {
    let (tx, rx) = mpsc::channel::<Job>();
    std::thread::Builder::new()
        .name("saf-store-worker".into())
        .spawn(move || {
            for job in rx {
                if let Some(ev) = run_job(&pk, job, &proxy)
                    && proxy.send_event(ev).is_err()
                {
                    break;
                }
            }
        })
        .expect("can start a thread");
    tx
}

/// One job; its progress goes to `proxy` as it happens, its end is returned.
fn run_job(
    pk: &Result<Box<dyn Packages>, PkError>,
    job: Job,
    proxy: &EventLoopProxy<Ev>,
) -> Option<Ev> {
    let (removing, id) = match job {
        Job::Refresh => {
            let r = match pk {
                Ok(pk) => pk.list().map(|a| (a, pk.online())),
                Err(e) => Err(e.clone()),
            };
            return Some(Ev::Listed(r));
        }
        Job::Launch(_) => return None,
        Job::Install(id) => (false, id),
        Job::Remove(id) => (true, id),
    };
    let Ok(pk) = pk else {
        return Some(Ev::Done(id.name, Err(PkError::Busy)));
    };
    let mut on = |s| {
        let _ = proxy.send_event(Ev::Step(id.name.clone(), s));
    };
    let r = if removing {
        pk.remove(&id, &mut on)
    } else {
        pk.install(&id, &mut on)
    };
    if let Err(e) = &r {
        let verb = if removing { "remove" } else { "install" };
        eprintln!("saf-store: {verb} {}: {e:?}", id.name);
    }
    Some(Ev::Done(id.name, r))
}

/// Start the app's launcher, detached.
fn launch(package: &str) {
    let path = desktop_file(package);
    match Command::new("gio")
        .arg("launch")
        .arg(&path)
        .stdin(Stdio::null())
        .spawn()
    {
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(e) => eprintln!("saf-store: can't open {}: {e}", path.display()),
    }
}

struct Ui {
    store: Store,
    look: Look,
    jobs: Sender<Job>,
    gpu: Option<(Gpu, Renderer)>,
    scene: Scene,
    cursor: (f32, f32),
    mods: ModifiersState,
    /// A refresh asked for and not answered yet.
    refreshing: bool,
}

/// Run the window with `pk` as the package system. `claim` makes this the
/// window a second start brings forward.
pub fn run(
    pk: Result<Box<dyn Packages>, PkError>,
    claim: Option<single::Claim>,
) -> anyhow::Result<()> {
    let el = EventLoop::<Ev>::with_user_event().build()?;
    if let Some(claim) = claim {
        let proxy = el.create_proxy();
        single::listen(claim, move |_| {
            let _ = proxy.send_event(Ev::Show);
        });
    }
    let jobs = worker(pk, el.create_proxy());
    let mut ui = Ui {
        store: Store::new(),
        look: Look::default(),
        jobs,
        gpu: None,
        scene: Scene::default(),
        cursor: (0.0, 0.0),
        mods: ModifiersState::empty(),
        refreshing: false,
    };
    ui.refresh();
    el.run_app(&mut ui)?;
    Ok(())
}

impl Ui {
    fn refresh(&mut self) {
        if !self.refreshing {
            self.refreshing = true;
            let _ = self.jobs.send(Job::Refresh);
        }
    }

    fn job(&mut self, job: Option<Job>) {
        match job {
            Some(Job::Launch(p)) => launch(&p),
            Some(Job::Refresh) => self.refresh(),
            Some(j) => {
                let _ = self.jobs.send(j);
            }
            None => {}
        }
    }

    fn act(&mut self, a: Act) {
        let j = self.store.act(a);
        self.job(j);
    }

    fn redraw(&self) {
        if let Some((gpu, _)) = &self.gpu {
            gpu.window.request_redraw();
        }
    }

    fn scale(&self) -> f64 {
        self.gpu
            .as_ref()
            .map_or(1.0, |(g, _)| g.window.scale_factor())
    }

    fn scroll(&mut self, dy: f32) {
        self.look.scroll = (self.look.scroll + dy).clamp(0.0, self.scene.scroll_max);
        self.redraw();
    }

    fn draw(&mut self) {
        let Some((gpu, renderer)) = &mut self.gpu else {
            return;
        };
        let scale = gpu.window.scale_factor() as f32;
        let size = gpu.window.inner_size();
        let (w, h) = (size.width as f32 / scale, size.height as f32 / scale);
        renderer.set_scale(scale);
        self.scene = build(&self.store, &self.look, w, h, Instant::now());
        self.look.scroll = self.look.scroll.min(self.scene.scroll_max);
        renderer.draw(&self.scene, w, h, (size.width, size.height), 1.0);
        gpu.present();
    }

    fn key(&mut self, event: &winit::event::KeyEvent, el: &ActiveEventLoop) {
        let ctrl = self.mods.control_key();
        match &event.logical_key {
            Key::Character(c) if ctrl && (c == "q" || c == "w") => el.exit(),
            Key::Named(NamedKey::Escape) => {
                if !self.store.query.is_empty() {
                    self.act(Act::Type(String::new()));
                } else if let Some(p) = self.store.open.clone() {
                    self.act(Act::Toggle(p));
                } else {
                    el.exit();
                }
            }
            Key::Named(NamedKey::Backspace) => {
                let mut q = self.store.query.clone();
                q.pop();
                self.act(Act::Type(q));
                self.look.scroll = 0.0;
            }
            Key::Named(NamedKey::ArrowDown) => self.scroll(LINE),
            Key::Named(NamedKey::ArrowUp) => self.scroll(-LINE),
            Key::Named(NamedKey::PageDown) => self.scroll(300.0),
            Key::Named(NamedKey::PageUp) => self.scroll(-300.0),
            _ if !ctrl && !self.mods.alt_key() && !self.mods.super_key() => {
                if let Some(text) = &event.text
                    && !text.is_empty()
                    && !text.chars().any(char::is_control)
                {
                    let q = format!("{}{text}", self.store.query);
                    self.act(Act::Type(q));
                    self.look.scroll = 0.0;
                }
            }
            _ => {}
        }
        self.redraw();
    }
}

impl ApplicationHandler<Ev> for Ui {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title(TITLE)
            .with_name(APP_ID, APP_ID)
            .with_inner_size(LogicalSize::new(SIZE.0, SIZE.1));
        match Gpu::create(el, attrs).and_then(|(gpu, gl)| Ok((gpu, Renderer::new(gl)?))) {
            Ok(g) => {
                g.0.window.request_redraw();
                self.gpu = Some(g);
            }
            Err(e) => {
                eprintln!("saf-store: no window: {e:#}");
                el.exit();
            }
        }
    }

    fn user_event(&mut self, _el: &ActiveEventLoop, ev: Ev) {
        match ev {
            Ev::Listed(r) => {
                self.refreshing = false;
                if let Err(e) = &r {
                    eprintln!("saf-store: can't list apps: {e:?}");
                }
                self.store.on_list(r);
            }
            Ev::Step(p, s) => self.store.on_step(&p, s),
            Ev::Done(p, r) => {
                let j = self.store.on_done(&p, r);
                self.job(j);
            }
            Ev::Show => {
                if let Some((g, _)) = &self.gpu {
                    g.window.focus_window();
                    g.window
                        .request_user_attention(Some(UserAttentionType::Informational));
                }
            }
        }
        self.redraw();
    }

    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if self.gpu.as_ref().is_none_or(|(g, _)| g.window.id() != id) {
            return;
        }
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::Resized(size) => {
                if let Some((gpu, _)) = &self.gpu {
                    gpu.resize(size.width, size.height);
                }
                self.redraw();
            }
            WindowEvent::ScaleFactorChanged { .. } => self.redraw(),
            WindowEvent::RedrawRequested => self.draw(),
            // Back from elsewhere: something may have been installed or removed.
            WindowEvent::Focused(true) => self.refresh(),
            WindowEvent::CursorMoved { position, .. } => {
                let s = self.scale();
                self.cursor = ((position.x / s) as f32, (position.y / s) as f32);
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                if let Some(a) = hit(&self.scene, self.cursor.0, self.cursor.1) {
                    self.act(a);
                }
                self.redraw();
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let dy = match delta {
                    MouseScrollDelta::LineDelta(_, y) => -y * LINE,
                    MouseScrollDelta::PixelDelta(p) => -(p.y / self.scale()) as f32,
                };
                self.scroll(dy);
            }
            WindowEvent::ModifiersChanged(m) => self.mods = m.state(),
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                self.key(&event, el);
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if self.scene.animating {
            self.redraw();
            el.set_control_flow(ControlFlow::Poll);
        } else {
            el.set_control_flow(ControlFlow::Wait);
        }
    }
}
