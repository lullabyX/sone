use std::path::Path;

use tauri::State;

use crate::render_mode::{
    self, ActiveTrial, EffectivePath, EnvPreset, RenderDevice, RenderMode, Resolution,
};
use crate::AppState;
use crate::SoneError;

/// Why this rendering path is in use. Settings has a sentence for each.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RenderReason {
    Default,
    Environment,
    Settings,
    Nvidia,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderStatus {
    pub mode: RenderMode,
    pub path: EffectivePath,
    pub env_override: bool,
    pub nvidia: bool,
    pub reason: RenderReason,
    /// Set when another GPU renders instead of the NVIDIA one.
    pub gpu_vendor: Option<&'static str>,
}

fn reason_for(status: &Resolution, mode: RenderMode) -> RenderReason {
    if status.env_override {
        RenderReason::Environment
    } else if mode != RenderMode::Auto {
        RenderReason::Settings
    } else if status.nvidia && status.path == EffectivePath::Cpu {
        RenderReason::Nvidia
    } else {
        RenderReason::Default
    }
}

fn status_for(resolution: &Resolution, mode: RenderMode) -> RenderStatus {
    RenderStatus {
        mode,
        path: resolution.path,
        env_override: resolution.env_override,
        nvidia: resolution.nvidia,
        reason: reason_for(resolution, mode),
        gpu_vendor: match resolution.device {
            RenderDevice::Offload(node) => Some(node.vendor.name()),
            _ => None,
        },
    }
}

fn config_dir(state: &AppState) -> Result<&Path, SoneError> {
    state
        .settings_path
        .parent()
        .ok_or_else(|| SoneError::Io("Could not resolve config dir".into()))
}

fn active_trial(state: &AppState) -> std::sync::MutexGuard<'_, Option<ActiveTrial>> {
    state
        .render_trial
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[tauri::command]
pub fn get_render_status() -> RenderStatus {
    let (resolution, mode) = render_mode::launch_info()
        .map(|i| (i.resolution, i.mode))
        .unwrap_or_else(|| {
            (
                render_mode::resolve(RenderMode::Auto, EnvPreset::default(), false, None),
                RenderMode::Auto,
            )
        });
    status_for(&resolution, mode)
}

#[tauri::command]
pub fn set_render_mode(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    mode: String,
) -> Result<(), SoneError> {
    let mode = RenderMode::parse(&mode)
        .ok_or_else(|| SoneError::Parse(format!("invalid render mode: {mode}")))?;
    if active_trial(&state).is_some() {
        return Err(SoneError::user("render.trialRunning"));
    }
    let dir = config_dir(&state)?;
    let mut sidecar = render_mode::read_sidecar(dir);
    sidecar.pending = Some(mode);
    if !render_mode::write_sidecar(dir, &sidecar) {
        return Err(SoneError::user("render.saveFailed"));
    }
    render_mode::request_restart(&app);
    Ok(())
}

#[tauri::command]
pub fn get_render_trial(state: State<'_, AppState>) -> Option<ActiveTrial> {
    *active_trial(&state)
}

#[tauri::command]
pub fn confirm_render_mode(state: State<'_, AppState>) -> Result<(), SoneError> {
    let dir = config_dir(&state)?;
    let mut slot = active_trial(&state);
    let Some(trial) = *slot else {
        return Ok(());
    };
    let sidecar = render_mode::confirmed_sidecar(render_mode::read_sidecar(dir), &trial);
    if !render_mode::write_sidecar(dir, &sidecar) {
        return Err(SoneError::user("render.saveFailed"));
    }
    *slot = None;
    Ok(())
}

#[tauri::command]
pub fn revert_render_mode(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<(), SoneError> {
    revert_and_restart(&app, &state);
    Ok(())
}

#[tauri::command]
pub fn get_render_reverted() -> Option<RenderMode> {
    render_mode::launch_info().and_then(|i| i.reverted_to)
}

/// Taking the trial out of state is what makes Keep, Revert and the timer
/// mutually exclusive: whichever gets it first decides. The sidecar still
/// records the trial, so the next launch reverts it and reports the revert.
pub(crate) fn revert_and_restart(app: &tauri::AppHandle, state: &AppState) {
    let Some(_) = active_trial(state).take() else {
        return;
    };
    render_mode::request_restart(app);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reason_follows_the_resolution() {
        use crate::render_mode::*;
        let r = Resolution {
            action: EnvAction::SetDisableDmabuf,
            path: EffectivePath::Cpu,
            env_override: false,
            nvidia: true,
            device: RenderDevice::Default,
        };
        assert_eq!(reason_for(&r, RenderMode::Auto), RenderReason::Nvidia);
        assert_eq!(
            reason_for(
                &Resolution {
                    env_override: true,
                    ..r
                },
                RenderMode::Auto
            ),
            RenderReason::Environment
        );
        assert_eq!(reason_for(&r, RenderMode::Cpu), RenderReason::Settings);
        assert_eq!(
            reason_for(
                &Resolution {
                    nvidia: false,
                    action: EnvAction::Leave,
                    path: EffectivePath::Gpu,
                    env_override: false,
                    device: RenderDevice::Default
                },
                RenderMode::Auto
            ),
            RenderReason::Default
        );
    }

    #[test]
    fn status_names_the_other_gpu() {
        use crate::render_mode::*;
        let r = Resolution {
            action: EnvAction::Leave,
            path: EffectivePath::Gpu,
            env_override: false,
            nvidia: true,
            device: RenderDevice::Offload(RenderNode {
                minor: 129,
                vendor: GpuVendor::Amd,
            }),
        };
        let json = |mode| serde_json::to_value(status_for(&r, mode)).unwrap();
        assert_eq!(json(RenderMode::Auto)["reason"], "default");
        assert_eq!(json(RenderMode::Auto)["gpuVendor"], "AMD");
        assert_eq!(json(RenderMode::Gpu)["reason"], "settings");
        assert_eq!(json(RenderMode::Gpu)["gpuVendor"], "AMD");
    }

    #[test]
    fn reasons_keep_the_names_the_frontend_translates() {
        let names = serde_json::to_value([
            RenderReason::Default,
            RenderReason::Environment,
            RenderReason::Settings,
            RenderReason::Nvidia,
        ]);
        assert_eq!(
            names.unwrap(),
            serde_json::json!(["default", "environment", "settings", "nvidia"])
        );
    }

    #[test]
    fn only_an_offload_gpu_is_named() {
        let status = status_for(
            &render_mode::resolve(RenderMode::Auto, EnvPreset::default(), true, None),
            RenderMode::Auto,
        );
        assert_eq!(status.reason, RenderReason::Nvidia);
        assert_eq!(status.gpu_vendor, None);
    }
}
