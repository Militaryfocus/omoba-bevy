//! Android renderer guard: Vulkan first, an automatic OpenGL ES 3 fallback, and a
//! crash log that survives the process.
//!
//! The official 0.44.0 APK closed silently on an Android 12 phone. The renderer had
//! no fallback: wgpu was compiled with Vulkan only, so a missing or failing Vulkan
//! driver ended the process before the first frame. This guard
//!
//! * probes Vulkan (instance, adapter and a device with Bevy's own feature/limit
//!   request) before Bevy builds its renderer, and selects GLES3 when that fails;
//! * records "pending <backend>" before the first frame and "stable <backend>"
//!   once frames have been presented for a while. A launch that dies inside the
//!   driver (a native crash cannot be caught) leaves "pending vulkan" behind, so
//!   the next launch starts on GLES3 instead of crashing again;
//! * appends every Rust panic with a backtrace to `omoba-crash.log` in the app's
//!   private files folder. `OmobaActivity` exports it, together with Android's own
//!   exit record and the app's log, to Downloads/Omoba on the next start.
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

/// What the previous launch left behind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LaunchState {
    /// Rendering started on this backend but never became stable (the process died).
    Pending(Backend),
    /// This backend presented frames for [`STABLE_SECONDS`].
    Stable(Backend),
}

impl LaunchState {
    pub(crate) fn encode(self) -> String {
        match self {
            LaunchState::Pending(backend) => format!("pending {}", backend.name()),
            LaunchState::Stable(backend) => format!("stable {}", backend.name()),
        }
    }

    pub(crate) fn decode(text: &str) -> Option<Self> {
        let mut words = text.split_whitespace();
        let kind = words.next()?;
        let backend = Backend::parse(words.next()?)?;
        match kind {
            "pending" => Some(LaunchState::Pending(backend)),
            "stable" => Some(LaunchState::Stable(backend)),
            _ => None,
        }
    }
}

/// The backend to try first, from the previous launch's record.
pub(crate) fn choose_backend(previous: Option<LaunchState>) -> Backend {
    match previous {
        None | Some(LaunchState::Stable(Backend::Vulkan)) => Backend::Vulkan,
        // The last Vulkan launch died before rendering became stable.
        Some(LaunchState::Pending(Backend::Vulkan)) => Backend::Gles,
        // Vulkan failed on this phone before; GLES3 works.
        Some(LaunchState::Stable(Backend::Gles)) => Backend::Gles,
        // GLES3 died too: try Vulkan again instead of locking the player out.
        Some(LaunchState::Pending(Backend::Gles)) => Backend::Vulkan,
    }
}

pub(crate) fn read_state(dir: &Path) -> Option<LaunchState> {
    std::fs::read_to_string(dir.join(STATE_FILE))
        .ok()
        .as_deref()
        .and_then(LaunchState::decode)
}

pub(crate) fn write_state(dir: &Path, state: LaunchState) {
    let path = dir.join(STATE_FILE);
    let temporary = dir.join(format!("{STATE_FILE}.tmp"));
    let written = std::fs::write(&temporary, state.encode())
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

fn append_panic(path: &Path, info: &std::panic::PanicHookInfo<'_>) {
    use std::io::Write;
    if std::fs::metadata(path).is_ok_and(|meta| meta.len() > CRASH_LOG_LIMIT) {
        let _ = std::fs::remove_file(path);
    }
    let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    else {
        return;
    };
    let thread = std::thread::current();
    let _ = writeln!(
        file,
        "=== panic unix={} version={} thread={} ===\n{info}\n{}\n",
        unix_seconds(),
        env!("CARGO_PKG_VERSION"),
        thread.name().unwrap_or("unnamed"),
        std::backtrace::Backtrace::force_capture(),
    );
    let _ = file.sync_all();
}

/// Appends every panic to `omoba-crash.log` and then runs the previous hook.
pub fn install_crash_log() {
    let Some(dir) = data_dir() else {
        return;
    };
    let path = dir.join(CRASH_FILE);
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        append_panic(&path, info);
        previous(info);
    }));
}

#[cfg(target_os = "android")]
mod android {
    use super::*;
    use bevy::prelude::*;

    #[derive(Resource, Clone)]
    pub(crate) struct RenderGuard {
        pub(crate) dir: PathBuf,
        pub(crate) backend: Backend,
    }

    /// Creates a Vulkan device the way Bevy will and drops it again.
    fn vulkan_probe(dir: &Path) -> Result<String, String> {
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
        // Device creation alone succeeded on Maleoon B280, but Bevy's prepass
        // subsequently crashed while creating a bind group layout. Exercise the
        // empty layout and its allocation before declaring the probe successful.
        append_report(dir, "vulkan probe: creating empty bind group layout");
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("omoba-vulkan-probe-empty"),
            entries: &[],
        });
        if let Some(error) = bevy::tasks::block_on(scope.pop()) {
            return Err(format!("Vulkan empty layout validation failed: {error}"));
        }
        append_report(dir, "vulkan probe: allocating empty bind group");
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("omoba-vulkan-probe-empty-group"),
            layout: &layout,
            entries: &[],
        });
        if let Some(error) = bevy::tasks::block_on(scope.pop()) {
            return Err(format!("Vulkan empty group validation failed: {error}"));
        }
        drop(group);
        drop(layout);
        append_report(dir, "vulkan probe: empty bind group passed");
        drop(queue);
        drop(device);
        let limits = adapter.limits();
        Ok(format!(
            "{} ({:?}, driver {} {}, vendor 0x{:x} device 0x{:x}); features {:?};              limits: bind_groups {} bindings_per_group {} storage_buffers/stage {}              uniform_buffers/stage {} sampled_textures/stage {} samplers/stage {}              storage_textures/stage {} texture_2d {} uniform_buffer_binding {}              storage_buffer_binding {}",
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
        let previous = read_state(dir);
        let mut backend = choose_backend(previous);
        append_report(
            dir,
            &format!(
                "launch {} previous={}",
                env!("CARGO_PKG_VERSION"),
                previous.map_or_else(|| "none".to_string(), LaunchState::encode)
            ),
        );
        if backend == Backend::Vulkan {
            // A driver crash inside the probe falls back on the next launch.
            write_state(dir, LaunchState::Pending(Backend::Vulkan));
            match std::panic::catch_unwind(|| vulkan_probe(dir)) {
                Ok(Ok(adapter)) => append_report(dir, &format!("vulkan probe ok: {adapter}")),
                Ok(Err(error)) => {
                    append_report(dir, &format!("vulkan probe failed: {error}"));
                    backend = Backend::Gles;
                }
                Err(_) => {
                    append_report(dir, "vulkan probe panicked (see omoba-crash.log)");
                    backend = Backend::Gles;
                }
            }
        }
        write_state(dir, LaunchState::Pending(backend));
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
            write_state(&guard.dir, LaunchState::Stable(guard.backend));
            append_report(
                &guard.dir,
                &format!("{} stable after {} frames", guard.backend.name(), *frames),
            );
            *done = true;
        }
    }
}

/// Android: the RenderPlugin for the selected backend plus the stability marker.
/// Other platforms keep Bevy's defaults and never call this.
#[cfg(target_os = "android")]
pub fn configure(app: &mut bevy::prelude::App) -> bevy::render::RenderPlugin {
    use bevy::prelude::*;
    use bevy::render::settings::{RenderCreation, WgpuSettings};
    let backend = match data_dir() {
        Some(dir) => {
            let backend = android::select(&dir);
            app.insert_resource(android::RenderGuard { dir, backend })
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
    fn launch_state_round_trips() {
        for backend in [Backend::Vulkan, Backend::Gles] {
            for state in [LaunchState::Pending(backend), LaunchState::Stable(backend)] {
                assert_eq!(LaunchState::decode(&state.encode()), Some(state));
            }
        }
        assert_eq!(LaunchState::decode(""), None);
        assert_eq!(LaunchState::decode("pending metal"), None);
        assert_eq!(LaunchState::decode("broken vulkan"), None);
    }

    #[test]
    fn a_crashed_vulkan_launch_falls_back_to_gles() {
        assert_eq!(choose_backend(None), Backend::Vulkan);
        assert_eq!(choose_backend(Some(LaunchState::Stable(Backend::Vulkan))), Backend::Vulkan);
        assert_eq!(choose_backend(Some(LaunchState::Pending(Backend::Vulkan))), Backend::Gles);
        assert_eq!(choose_backend(Some(LaunchState::Stable(Backend::Gles))), Backend::Gles);
        // GLES died as well: Vulkan gets another chance.
        assert_eq!(choose_backend(Some(LaunchState::Pending(Backend::Gles))), Backend::Vulkan);
    }

    #[test]
    fn state_file_survives_a_rewrite() {
        let dir = std::env::temp_dir().join(format!("omoba-render-guard-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(read_state(&dir), None);
        write_state(&dir, LaunchState::Pending(Backend::Vulkan));
        assert_eq!(read_state(&dir), Some(LaunchState::Pending(Backend::Vulkan)));
        write_state(&dir, LaunchState::Stable(Backend::Gles));
        assert_eq!(read_state(&dir), Some(LaunchState::Stable(Backend::Gles)));
        append_report(&dir, "test line");
        assert!(std::fs::read_to_string(dir.join(REPORT_FILE)).unwrap().contains("test line"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
