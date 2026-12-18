//! Versioned, length-prefixed JSON protocol shared by Explorer and the app.

use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::context::MenuContext;

pub const PIPE_NAME: &str = r"\\.\pipe\arem-menu-v1";
/// Dedicated pipe for the on-demand compatibility renderer.
///
/// The lightweight Win32 runtime owns [`PIPE_NAME`]; the GPUI compatibility
/// server owns this pipe so a renderer fallback never competes for the resident
/// service name.
pub const COMPAT_PIPE_NAME: &str = r"\\.\pipe\arem-compat-v1";
pub const MAX_IPC_FRAME_BYTES: usize = 4 * 1024 * 1024;

/// Only the input needed for bypass policy. No selection or menu data.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PopupProbe {
    pub window_class: String,
    pub shift_down: bool,
    pub ctrl_down: bool,
    pub alt_down: bool,
    pub win_down: bool,
}

/// Per-popup file extension policy negotiated for the Explorer hook.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PopupFilePolicy {
    pub fast_menu_extensions: Vec<String>,
    pub light_icon_extensions: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IpcRequest {
    ShowContextMenu {
        request_id: u64,
        context: MenuContext,
    },
    Ping {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        popup: Option<PopupProbe>,
    },
    MenuTimings,
    OpenStudio,
    PreviewPopup,
    ReloadConfig,
    /// Arms the resident runtime's one-shot, 60-second inspector slot.
    ArmInspector,
    /// Takes the one-shot snapshot. The runtime drops its copy immediately.
    TakeInspectorSnapshot,
    /// Cancels the pending arm and drops any capture held by the runtime.
    CancelInspector,
    /// Asks the resident runtime to shut down gracefully.
    ///
    /// Additive in 0.2.3 so installers and the uninstaller can stop a running
    /// `arem-runtime.exe`/`arem-app.exe` without killing unrelated processes.
    /// Existing requests, responses and their wire formats are unchanged, so
    /// older hooks and clients keep working; older servers simply do not
    /// understand this new request.
    StopResident,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IpcResponse {
    MenuTimings {
        rows: Vec<String>,
    },
    Dismissed {
        request_id: u64,
    },
    InvokeNative {
        request_id: u64,
        command_id: u32,
    },
    ExecutedCustom {
        request_id: u64,
        item_id: String,
    },
    FallbackNative {
        request_id: u64,
        reason: String,
    },
    Pong {
        version: String,
        enabled: bool,
        #[serde(default)]
        lazy_submenus: bool,
        /// Optional built-in icon skip manifest negotiated for this config generation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        icon_skip: Option<crate::menu::IconSkipManifest>,
        /// Optional per-extension fast menu/light icon policy for this popup.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file_policy: Option<PopupFilePolicy>,
    },
    /// Intermediate frame. The client answers on the original connection, on the owning thread.
    Expand {
        request_id: u64,
        index: usize,
    },
    /// Confirmation for a reload request. The previous valid settings stay
    /// active when `ok` is false and `error` carries the reason.
    ReloadResult {
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// One-shot inspector capture supplied by the resident runtime.
    InspectorSnapshot {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context: Option<MenuContext>,
    },
    Ack,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SubmenuReply {
    pub request_id: u64,
    pub index: usize,
    pub items: Vec<crate::NativeMenuItem>,
}

/// Writes a little-endian `u32` byte length followed by one UTF-8 JSON value.
pub fn write_frame<W: Write, T: Serialize + ?Sized>(mut writer: W, value: &T) -> io::Result<()> {
    // Reserve the header in the serialization buffer. A byte-mode pipe can
    // send both parts in one overlapped write without an extra allocation.
    let mut payload = BoundedPayload(Vec::with_capacity(256));
    payload.0.extend_from_slice(&[0; 4]);
    serde_json::to_writer(&mut payload, value)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    let length = (payload.0.len() - 4) as u32;
    payload.0[..4].copy_from_slice(&length.to_le_bytes());
    writer.write_all(&payload.0)
}

pub fn read_frame<R: Read, T: DeserializeOwned>(mut reader: R) -> io::Result<T> {
    let mut prefix = [0; 4];
    reader.read_exact(&mut prefix)?;
    let len = u32::from_le_bytes(prefix) as usize;
    if len == 0 || len > MAX_IPC_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid IPC frame length",
        ));
    }
    let mut payload = vec![0; len];
    reader.read_exact(&mut payload)?;
    serde_json::from_slice(&payload).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

struct BoundedPayload(Vec<u8>);

impl Write for BoundedPayload {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX_IPC_FRAME_BYTES + 4 - self.0.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "IPC frame is too large",
            ));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popup_hint_keeps_the_v1_ping_wire_format() {
        #[derive(Deserialize, Debug, PartialEq)]
        #[serde(tag = "type", rename_all = "snake_case")]
        enum Legacy {
            Ping,
        }
        let plain = IpcRequest::Ping { popup: None };
        let old = r#"{"type":"ping"}"#;
        assert_eq!(serde_json::from_str::<IpcRequest>(old).unwrap(), plain);
        assert_eq!(serde_json::to_string(&plain).unwrap(), old);
        let hinted = IpcRequest::Ping {
            popup: Some(PopupProbe {
                window_class: "WorkerW".into(),
                shift_down: true,
                ..Default::default()
            }),
        };
        let data = serde_json::to_string(&hinted).unwrap();
        assert_eq!(serde_json::from_str::<Legacy>(&data).unwrap(), Legacy::Ping);
        assert_eq!(serde_json::from_str::<IpcRequest>(&data).unwrap(), hinted);
    }

    #[test]
    fn frame_header_and_payload_use_one_write_and_preserve_the_payload_limit() {
        #[derive(Default)]
        struct Sink(usize);
        impl Write for Sink {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0 += 1;
                assert_eq!(bytes.len(), MAX_IPC_FRAME_BYTES + 4);
                assert_eq!(&bytes[..4], &(MAX_IPC_FRAME_BYTES as u32).to_le_bytes());
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut sink = Sink::default();
        write_frame(&mut sink, &"x".repeat(MAX_IPC_FRAME_BYTES - 2)).unwrap();
        assert_eq!(sink.0, 1);
    }

    #[test]
    fn framed_requests_and_responses_round_trip_in_order() {
        let request = IpcRequest::ShowContextMenu {
            request_id: 42,
            context: MenuContext::sample_shift_file(),
        };
        let response = IpcResponse::InvokeNative {
            request_id: 42,
            command_id: 0x1000,
        };
        let mut bytes = Vec::new();
        write_frame(&mut bytes, &request).unwrap();
        let first_len = bytes.len();
        assert_eq!(
            u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize,
            first_len - 4
        );
        write_frame(&mut bytes, &response).unwrap();
        let mut reader = bytes.as_slice();
        assert_eq!(read_frame::<_, IpcRequest>(&mut reader).unwrap(), request);
        assert_eq!(read_frame::<_, IpcResponse>(&mut reader).unwrap(), response);
        assert!(reader.is_empty());
    }

    #[test]
    fn old_pong_and_menu_items_default_to_eager_capture() {
        let old = r#"{"type":"pong","version":"0.1.0","enabled":true}"#;
        assert!(matches!(
            serde_json::from_str::<IpcResponse>(old).unwrap(),
            IpcResponse::Pong {
                enabled: true,
                lazy_submenus: false,
                icon_skip: None,
                file_policy: None,
                ..
            }
        ));
        // A new Pong without icon_skip omits the field cleanly for legacy hooks.
        let plain_pong = IpcResponse::Pong {
            version: "0.2.2".into(),
            enabled: true,
            lazy_submenus: true,
            icon_skip: None,
            file_policy: None,
        };
        let plain_json = serde_json::to_string(&plain_pong).unwrap();
        assert!(!plain_json.contains("icon_skip"));
        assert!(!plain_json.contains("file_policy"));
        // A new Pong with icon_skip round-trips and remains readable by legacy decoders.
        #[derive(Deserialize, Debug, PartialEq)]
        #[serde(tag = "type", rename_all = "snake_case")]
        enum LegacyPong {
            Pong {
                version: String,
                enabled: bool,
                #[serde(default)]
                lazy_submenus: bool,
            },
        }
        let manifest_pong = IpcResponse::Pong {
            version: "0.2.2".into(),
            enabled: true,
            lazy_submenus: true,
            icon_skip: Some(crate::IconSkipManifest {
                generation: 4,
                mode: crate::IconSkipMode::Enabled,
                verbs: vec!["copy".into(), "cut".into()],
            }),
            file_policy: None,
        };
        let manifest_json = serde_json::to_string(&manifest_pong).unwrap();
        assert_eq!(
            serde_json::from_str::<IpcResponse>(&manifest_json).unwrap(),
            manifest_pong
        );
        assert_eq!(
            serde_json::from_str::<LegacyPong>(&manifest_json).unwrap(),
            LegacyPong::Pong {
                version: "0.2.2".into(),
                enabled: true,
                lazy_submenus: true,
            }
        );
        let item = crate::NativeMenuItem {
            command_id: 9,
            ..Default::default()
        };
        let json = serde_json::to_string(&item).unwrap();
        assert!(!json.contains("deferred"));
        assert_eq!(
            serde_json::from_str::<crate::NativeMenuItem>(&json).unwrap(),
            item
        );
        let legacy_stats: crate::MenuCaptureStats =
            serde_json::from_str(r#"{"probe_us":12,"total_us":45,"icons_us":18}"#).unwrap();
        assert_eq!(legacy_stats.icon_stats, None);
        let stats = crate::MenuCaptureStats {
            icons_us: 42,
            icon_stats: Some(crate::IconCaptureStats {
                candidates: 5,
                converted: 2,
                failed: 1,
                budget_capped: 1,
                skipped_builtin: 1,
                would_skip_builtin: 0,
                image_bytes: 3072,
            }),
            ..Default::default()
        };
        let stats_json = serde_json::to_string(&stats).unwrap();
        assert_eq!(
            serde_json::from_str::<crate::MenuCaptureStats>(&stats_json).unwrap(),
            stats
        );
        let pre_a04_stats: crate::IconCaptureStats = serde_json::from_str(
            r#"{"candidates":4,"converted":3,"failed":1,"budget_capped":0,"image_bytes":1024}"#,
        )
        .unwrap();
        assert_eq!(pre_a04_stats.skipped_builtin, 0);
        assert_eq!(pre_a04_stats.would_skip_builtin, 0);
    }

    #[test]
    fn popup_file_policy_pong_round_trips_and_keeps_the_legacy_wire_format() {
        let default = PopupFilePolicy::default();
        assert!(default.fast_menu_extensions.is_empty());
        assert!(default.light_icon_extensions.is_empty());
        assert_eq!(
            serde_json::from_str::<PopupFilePolicy>("{}").unwrap(),
            default
        );
        let partial: PopupFilePolicy =
            serde_json::from_str(r#"{"fast_menu_extensions":["txt"]}"#).unwrap();
        assert_eq!(partial.fast_menu_extensions, ["txt"]);
        assert!(partial.light_icon_extensions.is_empty());

        let pong = IpcResponse::Pong {
            version: "0.2.3".into(),
            enabled: true,
            lazy_submenus: true,
            icon_skip: None,
            file_policy: Some(PopupFilePolicy {
                fast_menu_extensions: vec!["txt".into(), "md".into()],
                light_icon_extensions: vec!["pdf".into()],
            }),
        };
        let json = serde_json::to_string(&pong).unwrap();
        assert!(json.contains("file_policy"));
        assert_eq!(serde_json::from_str::<IpcResponse>(&json).unwrap(), pong);

        #[derive(Deserialize, Debug, PartialEq)]
        #[serde(tag = "type", rename_all = "snake_case")]
        enum LegacyPong {
            Pong {
                version: String,
                enabled: bool,
                #[serde(default)]
                lazy_submenus: bool,
            },
        }
        assert_eq!(
            serde_json::from_str::<LegacyPong>(&json).unwrap(),
            LegacyPong::Pong {
                version: "0.2.3".into(),
                enabled: true,
                lazy_submenus: true,
            }
        );

        let plain = IpcResponse::Pong {
            version: "0.2.3".into(),
            enabled: true,
            lazy_submenus: false,
            icon_skip: None,
            file_policy: None,
        };
        assert!(
            !serde_json::to_string(&plain)
                .unwrap()
                .contains("file_policy")
        );
        let old: IpcResponse =
            serde_json::from_str(r#"{"type":"pong","version":"0.1.0","enabled":true}"#).unwrap();
        assert!(matches!(
            old,
            IpcResponse::Pong {
                file_policy: None,
                ..
            }
        ));
    }

    #[test]
    fn inspector_and_reload_extensions_round_trip_without_breaking_legacy_peers() {
        #[derive(Deserialize, Debug, PartialEq)]
        #[serde(tag = "type", rename_all = "snake_case")]
        enum LegacyRequest {
            Ping {
                #[serde(default)]
                popup: Option<PopupProbe>,
            },
            MenuTimings,
            OpenStudio,
            PreviewPopup,
            ReloadConfig,
        }

        for request in [
            IpcRequest::ArmInspector,
            IpcRequest::TakeInspectorSnapshot,
            IpcRequest::CancelInspector,
        ] {
            let json = serde_json::to_string(&request).unwrap();
            assert_eq!(serde_json::from_str::<IpcRequest>(&json).unwrap(), request);
        }
        assert_eq!(
            serde_json::to_string(&IpcRequest::ArmInspector).unwrap(),
            r#"{"type":"arm_inspector"}"#
        );
        assert_eq!(
            serde_json::to_string(&IpcRequest::TakeInspectorSnapshot).unwrap(),
            r#"{"type":"take_inspector_snapshot"}"#
        );
        assert_eq!(
            serde_json::to_string(&IpcRequest::CancelInspector).unwrap(),
            r#"{"type":"cancel_inspector"}"#
        );
        // Every request an older hook can send stays decodable by this build.
        for legacy in [
            r#"{"type":"ping"}"#,
            r#"{"type":"menu_timings"}"#,
            r#"{"type":"open_studio"}"#,
            r#"{"type":"preview_popup"}"#,
            r#"{"type":"reload_config"}"#,
        ] {
            assert!(serde_json::from_str::<IpcRequest>(legacy).is_ok());
        }
        assert!(serde_json::from_str::<LegacyRequest>(r#"{"type":"ping"}"#).is_ok());
        assert!(serde_json::from_str::<LegacyRequest>(r#"{"type":"reload_config"}"#).is_ok());

        let ok = IpcResponse::ReloadResult {
            ok: true,
            error: None,
        };
        let ok_json = serde_json::to_string(&ok).unwrap();
        assert_eq!(ok_json, r#"{"type":"reload_result","ok":true}"#);
        assert_eq!(serde_json::from_str::<IpcResponse>(&ok_json).unwrap(), ok);
        let failed = IpcResponse::ReloadResult {
            ok: false,
            error: Some("line 4: unknown key".into()),
        };
        let failed_json = serde_json::to_string(&failed).unwrap();
        assert_eq!(
            serde_json::from_str::<IpcResponse>(&failed_json).unwrap(),
            failed
        );
        // Legacy servers answer a reload with a bare Ack. Clients must accept it.
        let legacy_ack = r#"{"type":"ack"}"#;
        assert_eq!(
            serde_json::from_str::<IpcResponse>(legacy_ack).unwrap(),
            IpcResponse::Ack
        );
        // New servers still emit a plain Ack for legacy control requests.
        assert_eq!(
            serde_json::to_string(&IpcResponse::Ack).unwrap(),
            legacy_ack
        );

        let empty = IpcResponse::InspectorSnapshot { context: None };
        let empty_json = serde_json::to_string(&empty).unwrap();
        assert_eq!(empty_json, r#"{"type":"inspector_snapshot"}"#);
        assert_eq!(
            serde_json::from_str::<IpcResponse>(&empty_json).unwrap(),
            empty
        );
        let captured = IpcResponse::InspectorSnapshot {
            context: Some(MenuContext::sample_shift_file()),
        };
        let captured_json = serde_json::to_string(&captured).unwrap();
        assert_eq!(
            serde_json::from_str::<IpcResponse>(&captured_json).unwrap(),
            captured
        );
    }

    #[test]
    fn stop_resident_is_additive_and_keeps_every_legacy_wire_format() {
        // The installer-facing graceful-exit request has a stable new tag.
        assert_eq!(
            serde_json::to_string(&IpcRequest::StopResident).unwrap(),
            r#"{"type":"stop_resident"}"#
        );
        assert_eq!(
            serde_json::from_str::<IpcRequest>(r#"{"type":"stop_resident"}"#).unwrap(),
            IpcRequest::StopResident
        );
        // Every request an older 0.2.2 hook can send still decodes identically.
        for (legacy, expected) in [
            (r#"{"type":"ping"}"#, IpcRequest::Ping { popup: None }),
            (r#"{"type":"menu_timings"}"#, IpcRequest::MenuTimings),
            (r#"{"type":"open_studio"}"#, IpcRequest::OpenStudio),
            (r#"{"type":"preview_popup"}"#, IpcRequest::PreviewPopup),
            (r#"{"type":"reload_config"}"#, IpcRequest::ReloadConfig),
            (r#"{"type":"arm_inspector"}"#, IpcRequest::ArmInspector),
            (
                r#"{"type":"take_inspector_snapshot"}"#,
                IpcRequest::TakeInspectorSnapshot,
            ),
        ] {
            assert_eq!(
                serde_json::from_str::<IpcRequest>(legacy).unwrap(),
                expected
            );
        }
        // Responses are untouched, including the bare Ack older clients expect.
        assert_eq!(
            serde_json::to_string(&IpcResponse::Ack).unwrap(),
            r#"{"type":"ack"}"#
        );
    }

    #[test]
    fn rejects_oversized_empty_truncated_and_invalid_frames() {
        for len in [0, (MAX_IPC_FRAME_BYTES + 1) as u32] {
            assert_eq!(
                read_frame::<_, IpcResponse>(&len.to_le_bytes()[..])
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidData
            );
        }
        assert_eq!(
            read_frame::<_, IpcResponse>(&[2, 0, 0, 0, b'{'][..])
                .unwrap_err()
                .kind(),
            io::ErrorKind::UnexpectedEof
        );
        assert_eq!(
            read_frame::<_, IpcResponse>(&[1, 0, 0, 0, b'!'][..])
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        let mut bytes = Vec::new();
        assert!(write_frame(&mut bytes, &"x".repeat(MAX_IPC_FRAME_BYTES)).is_err());
        assert!(bytes.is_empty());
    }
}
