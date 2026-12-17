//! Boost entry point: transparent click-through topmost overlay window,
//! optional offline PNG-sequence runner, and the winit event loop that drives
//! [`runtime::Runtime`].

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod hotkeys;
mod offline;
mod runtime;
mod stats;
mod tray;
mod winutil;

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use boost_gfx::{Gfx, ShaderCache, SwapChain};
use config::Config;
use runtime::{configure_overlay_window, Runtime};
use windows::Win32::Foundation::HWND;
use winit::dpi::PhysicalSize;
use winit::event::{Event, WindowEvent};
use winit::event_loop::{ControlFlow, EventLoop};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{WindowBuilder, WindowLevel};

fn parse_args() -> Result<Args> {
    let mut args = Args::default();
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--config" => {
                args.config = PathBuf::from(it.next().context("--config needs a path")?);
            }
            "--offline" => {
                args.offline = Some(PathBuf::from(it.next().context("--offline needs a path")?));
            }
            "--debug-png" => {
                args.debug_png = Some(PathBuf::from(
                    it.next().context("--debug-png needs a path")?,
                ));
            }
            "--shaders" => {
                args.shaders = Some(PathBuf::from(it.next().context("--shaders needs a path")?));
            }
            "--target" => {
                args.target = Some(it.next().context("--target needs a window title")?);
            }
            "--help" | "-h" => {
                println!(
                    "boost [--config config.toml] [--shaders dir] [--debug-png out.png]\n\
                     \x20     [--target \"window title\"] [--offline <png-dir-or-file>]\n\
                     Hotkeys (Ctrl+Alt): B attach / toggle Boost, F multiplier, U preset,\n\
                     L late warp, D debug view, S stats overlay, T Turbo/Turbo Zero, Q quit.\n\
                     A tray icon also offers toggle, open config.toml and quit."
                );
                std::process::exit(0);
            }
            other => anyhow::bail!("unknown argument: {other}"),
        }
    }
    Ok(args)
}

#[derive(Default)]
struct Args {
    config: PathBuf,
    shaders: Option<PathBuf>,
    offline: Option<PathBuf>,
    debug_png: Option<PathBuf>,
    target: Option<String>,
}

fn default_config_path(override_path: &std::path::Path) -> PathBuf {
    if !override_path.as_os_str().is_empty() {
        return override_path.to_path_buf();
    }
    if let Ok(p) = std::env::var("BOOST_CONFIG") {
        return PathBuf::from(p);
    }
    let mut candidates = vec![PathBuf::from("config.toml")];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("config.toml"));
            candidates.push(dir.join("../../../config.toml"));
            candidates.push(dir.join("../../../../config.toml"));
        }
    }
    candidates.push(PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../config.toml"
    )));
    for p in &candidates {
        if p.exists() {
            return p.clone();
        }
    }
    // Save a first-run default next to the executable if possible.
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            return dir.join("config.toml");
        }
    }
    PathBuf::from("config.toml")
}

fn shader_root(override_dir: &Option<PathBuf>) -> PathBuf {
    if let Some(p) = override_dir {
        return p.clone();
    }
    if let Some(p) = std::env::var_os("BOOST_SHADERS") {
        return PathBuf::from(p);
    }
    let cwd = PathBuf::from("shaders");
    if cwd.is_dir() {
        return cwd;
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for rel in [
                "shaders",
                "../../shaders",
                "../../../shaders",
                "../../../../shaders",
            ] {
                let p = dir.join(rel);
                if p.is_dir() {
                    return p;
                }
            }
        }
    }
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../shaders"))
}

fn hwnd_of(window: &winit::window::Window) -> Result<HWND> {
    let handle = window.window_handle().context("window handle")?;
    match handle.as_raw() {
        RawWindowHandle::Win32(h) => Ok(HWND(h.hwnd.get() as *mut std::ffi::c_void)),
        other => anyhow::bail!("unexpected window handle: {other:?}"),
    }
}

fn load_config(path: &std::path::Path) -> Config {
    match Config::load(path) {
        Ok(cfg) => cfg,
        Err(e) => {
            let cfg = Config::default();
            if !path.exists() {
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                if let Ok(text) = toml::to_string_pretty(&cfg) {
                    if std::fs::write(path, text).is_ok() {
                        tracing::info!(path = %path.display(), "wrote default config.toml");
                    }
                }
            }
            tracing::warn!("could not load {} ({e:?}); using defaults", path.display());
            cfg
        }
    }
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();
    let args = parse_args()?;
    let config_path = default_config_path(&args.config);
    let mut config = load_config(&config_path);
    if let Some(title) = &args.target {
        config.general.target_window_title = title.clone();
    }
    let shader_root = shader_root(&args.shaders);
    tracing::info!(
        config = %config_path.display(),
        shaders = %shader_root.display(),
        "Boost paths"
    );

    if let Some(input) = &args.offline {
        return offline::run(input, &config, &shader_root);
    }

    let event_loop = EventLoop::new().context("creating event loop")?;
    event_loop.set_control_flow(ControlFlow::WaitUntil(
        std::time::Instant::now() + Duration::from_millis(1),
    ));
    let monitor = event_loop.primary_monitor();
    let (mx, my, mw, mh) = match monitor {
        Some(m) => {
            let size = m.size();
            let pos = m.position();
            (pos.x, pos.y, size.width.max(320), size.height.max(240))
        }
        None => (0, 0, 1280, 720),
    };

    let window = WindowBuilder::new()
        .with_title("Boost")
        .with_decorations(false)
        .with_visible(false)
        .with_window_level(WindowLevel::AlwaysOnTop)
        .with_active(false)
        .with_inner_size(PhysicalSize::new(mw, mh))
        .with_resizable(false)
        .build(&event_loop)
        .context("creating overlay window")?;
    let hwnd = hwnd_of(&window)?;
    configure_overlay_window(hwnd);
    winutil::set_window_rect(hwnd, mx, my, mw as i32, mh as i32);

    let gfx = Gfx::create().context("creating D3D11 device")?;
    tracing::info!(
        adapter = %gfx.adapter_name,
        vram_mb = gfx.dedicated_video_memory / (1024 * 1024),
        "Boost starting (capture path)"
    );
    let cache = ShaderCache::new(shader_root).context("creating shader cache")?;
    let swap = SwapChain::new(&gfx, hwnd, mw, mh, true).context("creating swap chain")?;
    let mut runtime = Some(Runtime::new(
        gfx,
        cache,
        swap,
        hwnd,
        (mx, my),
        config_path,
        config,
        args.debug_png,
    )?);

    event_loop
        .run(move |event, elwt| {
            elwt.set_control_flow(ControlFlow::WaitUntil(
                std::time::Instant::now() + Duration::from_millis(1),
            ));
            match event {
                Event::WindowEvent {
                    event: WindowEvent::CloseRequested,
                    ..
                } => {
                    elwt.exit();
                }
                Event::WindowEvent {
                    event: WindowEvent::Resized(size),
                    ..
                } => {
                    if let Some(rt) = runtime.as_mut() {
                        if let Err(e) = rt.resize_dst(size.width, size.height) {
                            tracing::warn!("resize failed: {e:?}");
                        }
                    }
                }
                Event::AboutToWait => {
                    if let Some(rt) = runtime.as_mut() {
                        match rt.tick() {
                            Ok(true) => {}
                            Ok(false) => {
                                std::thread::sleep(Duration::from_millis(1));
                            }
                            Err(e) => {
                                tracing::error!("frame error: {e:?}");
                                std::thread::sleep(Duration::from_millis(2));
                            }
                        }
                        if rt.quit_requested() {
                            elwt.exit();
                        }
                    }
                }
                _ => {}
            }
        })
        .context("running event loop")?;
    Ok(())
}
