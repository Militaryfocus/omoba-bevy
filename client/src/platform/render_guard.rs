//! Android renderer guard: Vulkan first, an automatic OpenGL ES 3 fallback, and a
//! crash log that survives the process.
//!
//! * Vulkan is probed (instance, adapter and a device with Bevy's own feature/limit
//!   request) before Bevy builds its renderer; GLES3 is used when that fails.
//! * The state file records, per build, which backends have failed and which one
//!   the current launch is using ("pending"). A launch that dies inside the driver
//!   (a native crash cannot be caught) leaves its backend pending, and the next
//!   launch counts it as failed. A wgpu render error (Bevy's controlled exit) marks
//!   the backend failed directly and is written to the crash log.
//! * Vulkan is the main path. GLES3 is used only while Vulkan has failed and GLES3
//!   has not. When both have failed the game stays on Vulkan instead of alternating.
//!   A new build (version or versionCode) starts with a clean history.
//! * Every Rust panic and render error is appended to `omoba-crash.log` in the app's
//!   private files folder. `OmobaActivity` exports it, together with Android's own
//!   exit record and the app's log, to Download/Omoba on the next start.
//!
//! Graphics settings are not reduced on either backend.

use std::path::{Path, PathBuf};

pub(crate) const STATE_FILE: &str = "omoba-render-state";
pub(crate) const REPORT_FILE: &str = "omoba-render.txt";
pub(crate) const CRASH_FILE: &str = "omoba-crash.log";
const CRASH_LOG_LIMIT: u64 = 512 * 1024;
/// Frames and seconds of presented rendering after which a backend counts as working.
pub(crate) const STABLE_FRAMES: u32 = 120;
pub(crate) const STABLE_SECONDS: f32 = 5.0;

/// Identifies one installed build: the history resets when it changes.
pub(crate) fn build_id() -> &'static str {
    match option_env!("OMOBA_ANDROID_BUILD_ID") {
        Some(id) if !id.is_empty() => id,
        _ => env!("CARGO_PKG_VERSION"),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Backend {
    Vulkan,
    Gles,
}

impl Backend {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Backend::Vulkan => "vulkan",
            Backend::Gles => "gles",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "vulkan" => Some(Backend::Vulkan),
            "gles" => Some(Backend::Gles),
            _ => None,
        }
    }

    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub(crate) fn wgpu_backends(self) -> bevy::render::settings::Backends {
        match self {
            Backend::Vulkan => bevy::render::settings::Backends::VULKAN,
            Backend::Gles => bevy::render::settings::Backends::GL,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum Health {
    #[default]
    Unknown,
    Ok,
    Failed,
}

impl Health {
    const fn name(self) -> &'static str {
        match self {
            Health::Unknown => "unknown",
            Health::Ok => "ok",
            Health::Failed => "failed",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "unknown" => Some(Health::Unknown),
            "ok" => Some(Health::Ok),
            "failed" => Some(Health::Failed),
            _ => None,
        }
    }
}

/// Per-build record of what happened on each backend.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub(crate) struct History {
    pub(crate) build: String,
    pub(crate) vulkan: Health,
    pub(crate) gles: Health,
    /// The backend of a launch that has not reached stable rendering yet.
    pub(crate) pending: Option<Backend>,
}

impl History {
    pub(crate) fn fresh(build: &str) -> Self {
        History {
            build: build.to_string(),
            ..Default::default()
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn health(&self, backend: Backend) -> Health {
        match backend {
            Backend::Vulkan => self.vulkan,
            Backend::Gles => self.gles,
        }
    }

    pub(crate) fn set(&mut self, backend: Backend, health: Health) {
        match backend {
            Backend::Vulkan => self.vulkan = health,
            Backend::Gles => self.gles = health,
        }
    }

    pub(crate) fn encode(&self) -> String {
        format!(
            "build {}\nvulkan {}\ngles {}\npending {}\n",
            self.build,
            self.vulkan.name(),
            self.gles.name(),
            self.pending.map_or("none", Backend::name)
        )
    }

    /// Older single-line files ("pending vulkan") do not parse and start fresh.
    pub(crate) fn decode(text: &str) -> Option<Self> {
        let mut history = History::default();
        let mut seen = 0;
        for line in text.lines() {
            let mut words = line.split_whitespace();
            let (Some(key), Some(value)) = (words.next(), words.next()) else {
                continue;
            };
            match key {
                "build" => history.build = value.to_string(),
                "vulkan" => history.vulkan = Health::parse(value)?,
                "gles" => history.gles = Health::parse(value)?,
                "pending" => {
                    history.pending = match value {
                        "none" => None,
                        other => Some(Backend::parse(other)?),
                    }
                }
                _ => continue,
            }
            seen += 1;
        }
        (seen == 4 && !history.build.is_empty()).then_some(history)
    }
}

/// The history at the start of a launch: a new build starts clean, and a backend
/// left pending by the previous launch (the process died) counts as failed.
pub(crate) fn begin_launch(previous: Option<History>, build: &str) -> History {
    let mut history = match previous {
        Some(history) if history.build == build => history,
        _ => History::fresh(build),
    };
    if let Some(backend) = history.pending.take() {
        history.set(backend, Health::Failed);
    }
    history
}

/// Vulkan unless it failed while GLES3 has not. Both failed: stay on Vulkan.
pub(crate) fn choose_backend(history: &History) -> Backend {
    if history.vulkan == Health::Failed && history.gles != Health::Failed {
        Backend::Gles
    } else {
        Backend::Vulkan
    }
}

pub(crate) fn read_history(dir: &Path) -> Option<History> {
    std::fs::read_to_string(dir.join(STATE_FILE))
        .ok()
        .as_deref()
        .and_then(History::decode)
}

pub(crate) fn write_history(dir: &Path, history: &History) {
    let path = dir.join(STATE_FILE);
    let temporary = dir.join(format!("{STATE_FILE}.tmp"));
    let written = std::fs::write(&temporary, history.encode())
        .and_then(|()| std::fs::File::open(&temporary)?.sync_all())
        .and_then(|()| std::fs::rename(&temporary, &path));
    if let Err(error) = written {
        eprintln!("render guard: cannot write {}: {error}", path.display());
    }
}

fn unix_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

pub(crate) fn append_report(dir: &Path, line: &str) {
    use std::io::Write;
    let path = dir.join(REPORT_FILE);
    if std::fs::metadata(&path).is_ok_and(|meta| meta.len() > 64 * 1024) {
        let _ = std::fs::remove_file(&path);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(file, "[unix {}] {line}", unix_seconds());
    }
}

/// The app-private folder (Android `Context.getFilesDir()`); `None` off Android.
pub(crate) fn data_dir() -> Option<PathBuf> {
    #[cfg(target_os = "android")]
    {
        bevy::android::ANDROID_APP
            .get()
            .and_then(|app| app.internal_data_path())
    }
    #[cfg(not(target_os = "android"))]
    {
        None
    }
}

/// Appends one entry to the crash log that `OmobaActivity` exports.
pub(crate) fn append_crash_entry(dir: &Path, title: &str, body: &str) {
    use std::io::Write;
    let path = dir.join(CRASH_FILE);
    if std::fs::metadata(&path).is_ok_and(|meta| meta.len() > CRASH_LOG_LIMIT) {
        let _ = std::fs::remove_file(&path);
    }
    let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    else {
        return;
    };
    let _ = writeln!(
        file,
        "=== {title} unix={} version={} build={} ===\n{body}\n",
        unix_seconds(),
        env!("CARGO_PKG_VERSION"),
        build_id(),
    );
    let _ = file.sync_all();
}

/// Appends every panic to `omoba-crash.log` and then runs the previous hook.
pub fn install_crash_log() {
    let Some(dir) = data_dir() else {
        return;
    };
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        append_crash_entry(
            &dir,
            &format!("panic thread={}", thread.name().unwrap_or("unnamed")),
            &format!("{info}\n{}", std::backtrace::Backtrace::force_capture()),
        );
        previous(info);
    }));
}

#[cfg(target_os = "android")]
mod android {
    use super::*;
    use bevy::prelude::*;
    use bevy::render::error_handler::{RenderError, RenderErrorPolicy};

    #[derive(Resource, Clone)]
    pub(crate) struct RenderGuard {
        pub(crate) dir: PathBuf,
        pub(crate) backend: Backend,
    }

    /// Creates a Vulkan device the way Bevy will and drops it again.
    fn vulkan_probe() -> Result<String, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = bevy::tasks::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            apply_limit_buckets: false,
        }))
        .map_err(|error| format!("no Vulkan adapter: {error}"))?;
        let info = adapter.get_info();
        let mut features = adapter.features();
        if info.device_type == wgpu::DeviceType::DiscreteGpu {
            features.remove(wgpu::Features::MAPPABLE_PRIMARY_BUFFERS);
        }
        let descriptor = wgpu::DeviceDescriptor {
            label: Some("omoba-vulkan-probe"),
            required_features: features,
            required_limits: adapter.limits(),
            // SAFETY: matches Bevy's own device request (bevy_render renderer/mod.rs).
            experimental_features: unsafe { wgpu::ExperimentalFeatures::enabled() },
            ..Default::default()
        };
        let (device, queue) = bevy::tasks::block_on(adapter.request_device(&descriptor))
            .map_err(|error| format!("Vulkan device on {} failed: {error}", info.name))?;
        drop(queue);
        drop(device);
        let limits = adapter.limits();
        Ok(format!(
            "{} ({:?}, driver {} {}, vendor 0x{:x} device 0x{:x}); features {:?}; \
             limits: bind_groups {} bindings_per_group {} storage_buffers/stage {} \
             uniform_buffers/stage {} sampled_textures/stage {} samplers/stage {} \
             storage_textures/stage {} texture_2d {} uniform_buffer_binding {} \
             storage_buffer_binding {}",
            info.name,
            info.device_type,
            info.driver,
            info.driver_info,
            info.vendor,
            info.device,
            adapter.features(),
            limits.max_bind_groups,
            limits.max_bindings_per_bind_group,
            limits.max_storage_buffers_per_shader_stage,
            limits.max_uniform_buffers_per_shader_stage,
            limits.max_sampled_textures_per_shader_stage,
            limits.max_samplers_per_shader_stage,
            limits.max_storage_textures_per_shader_stage,
            limits.max_texture_dimension_2d,
            limits.max_uniform_buffer_binding_size,
            limits.max_storage_buffer_binding_size,
        ))
    }

    pub(crate) fn select(dir: &Path) -> Backend {
        let previous = read_history(dir);
        let mut history = begin_launch(previous.clone(), build_id());
        append_report(
            dir,
            &format!(
                "launch {} build {} previous=[{}] now vulkan={} gles={}",
                env!("CARGO_PKG_VERSION"),
                build_id(),
                previous.map_or_else(|| "none".to_string(), |h| h.encode().replace('\n', "; ")),
                history.vulkan.name(),
                history.gles.name(),
            ),
        );
        let mut backend = choose_backend(&history);
        if backend == Backend::Vulkan {
            // A driver crash inside the probe counts as a Vulkan failure next launch.
            history.pending = Some(Backend::Vulkan);
            write_history(dir, &history);
            let probe = std::panic::catch_unwind(vulkan_probe)
                .unwrap_or_else(|_| Err("probe panicked (see omoba-crash.log)".to_string()));
            match probe {
                Ok(adapter) => append_report(dir, &format!("vulkan probe ok: {adapter}")),
                Err(error) => {
                    append_report(dir, &format!("vulkan probe failed: {error}"));
                    history.set(Backend::Vulkan, Health::Failed);
                    backend = choose_backend(&history);
                    if backend == Backend::Vulkan {
                        append_report(dir, "gles failed earlier too; staying on vulkan");
                    }
                }
            }
        }
        history.pending = Some(backend);
        write_history(dir, &history);
        append_report(dir, &format!("selected {}", backend.name()));
        backend
    }

    pub(crate) fn mark_render_stable(
        guard: Res<RenderGuard>,
        time: Res<Time<Real>>,
        mut frames: Local<u32>,
        mut first_frame: Local<Option<f32>>,
        mut done: Local<bool>,
    ) {
        if *done {
            return;
        }
        *frames += 1;
        // Seconds since the first frame, not since process start.
        let first = *first_frame.get_or_insert(time.elapsed_secs());
        if *frames >= STABLE_FRAMES && time.elapsed_secs() - first >= STABLE_SECONDS {
            let mut history =
                read_history(&guard.dir).unwrap_or_else(|| History::fresh(build_id()));
            history.set(guard.backend, Health::Ok);
            history.pending = None;
            write_history(&guard.dir, &history);
            append_report(
                &guard.dir,
                &format!("{} stable after {} frames", guard.backend.name(), *frames),
            );
            *done = true;
        }
    }

    /// Bevy's default quits on any render error without leaving evidence. Record the
    /// error and the backend's failure first, then quit the same way.
    pub(crate) fn on_render_error(
        error: &RenderError,
        main_world: &mut World,
        _render_world: &mut World,
    ) -> RenderErrorPolicy {
        bevy::log::error!("Quitting the application due to {:?} RenderError", error.ty);
        if let Some(guard) = main_world.get_resource::<RenderGuard>().cloned() {
            let mut history =
                read_history(&guard.dir).unwrap_or_else(|| History::fresh(build_id()));
            history.set(guard.backend, Health::Failed);
            history.pending = None;
            write_history(&guard.dir, &history);
            append_report(
                &guard.dir,
                &format!("{} render error {:?}; marked failed", guard.backend.name(), error.ty),
            );
            append_crash_entry(
                &guard.dir,
                &format!("render error backend={} type={:?}", guard.backend.name(), error.ty),
                &format!("{}\nsource: {:?}", error.description, error.source),
            );
        }
        main_world.write_message(AppExit::error());
        RenderErrorPolicy::StopRendering
    }
}

/// Android: the RenderPlugin for the selected backend plus the stability marker and
/// the recording render-error handler. Other platforms keep Bevy's defaults.
#[cfg(target_os = "android")]
pub fn configure(app: &mut bevy::prelude::App) -> bevy::render::RenderPlugin {
    use bevy::prelude::*;
    use bevy::render::settings::{RenderCreation, WgpuSettings};
    let backend = match data_dir() {
        Some(dir) => {
            let backend = android::select(&dir);
            app.insert_resource(android::RenderGuard { dir, backend })
                .insert_resource(bevy::render::error_handler::RenderErrorHandler(
                    android::on_render_error,
                ))
                .add_systems(
                    Update,
                    android::mark_render_stable.run_if(resource_exists::<android::RenderGuard>),
                );
            backend
        }
        None => Backend::Vulkan,
    };
    bevy::render::RenderPlugin {
        render_creation: RenderCreation::Automatic(Box::new(WgpuSettings {
            backends: Some(backend.wgpu_backends()),
            ..default()
        })),
        ..default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_round_trips_and_old_files_start_fresh() {
        let mut history = History::fresh("0.47.0+470104");
        history.vulkan = Health::Failed;
        history.gles = Health::Ok;
        history.pending = Some(Backend::Gles);
        assert_eq!(History::decode(&history.encode()), Some(history));
        assert_eq!(History::decode("pending vulkan"), None);
        assert_eq!(History::decode(""), None);
        assert_eq!(History::decode("build x\nvulkan maybe\ngles ok\npending none\n"), None);
    }

    #[test]
    fn a_crashed_vulkan_launch_falls_back_to_gles_once() {
        let build = "b1";
        let mut h = begin_launch(None, build);
        assert_eq!(choose_backend(&h), Backend::Vulkan);
        h.pending = Some(Backend::Vulkan); // process dies
        let mut h = begin_launch(Some(h), build);
        assert_eq!(h.vulkan, Health::Failed);
        assert_eq!(choose_backend(&h), Backend::Gles);
        h.pending = Some(Backend::Gles); // GLES dies as well
        let mut h = begin_launch(Some(h), build);
        assert_eq!(h.gles, Health::Failed);
        // Both failed: stay on Vulkan, no alternation.
        assert_eq!(choose_backend(&h), Backend::Vulkan);
        h.pending = Some(Backend::Vulkan);
        let h = begin_launch(Some(h), build);
        assert_eq!(choose_backend(&h), Backend::Vulkan);
    }

    #[test]
    fn a_new_build_retries_vulkan_and_success_sticks() {
        let mut old = History::fresh("b1");
        old.vulkan = Health::Failed;
        old.gles = Health::Failed;
        old.pending = Some(Backend::Gles);
        let h = begin_launch(Some(old), "b2");
        assert_eq!(h, History::fresh("b2"));
        assert_eq!(choose_backend(&h), Backend::Vulkan);
        let mut ok = History::fresh("b2");
        ok.vulkan = Health::Failed;
        ok.gles = Health::Ok;
        assert_eq!(choose_backend(&begin_launch(Some(ok), "b2")), Backend::Gles);
    }

    #[test]
    fn state_and_crash_files_are_written() {
        let dir = std::env::temp_dir().join(format!("omoba-render-guard-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(read_history(&dir), None);
        let mut h = History::fresh("b1");
        h.pending = Some(Backend::Vulkan);
        write_history(&dir, &h);
        assert_eq!(read_history(&dir), Some(h));
        append_report(&dir, "test line");
        assert!(std::fs::read_to_string(dir.join(REPORT_FILE)).unwrap().contains("test line"));
        append_crash_entry(&dir, "render error backend=gles", "missing VERTEX_STORAGE");
        let crash = std::fs::read_to_string(dir.join(CRASH_FILE)).unwrap();
        assert!(crash.contains("render error backend=gles") && crash.contains("VERTEX_STORAGE"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
