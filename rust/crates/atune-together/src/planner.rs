// SPDX-License-Identifier: GPL-3.0-only
//! Guest playback planner — port of `TogetherGuestPlaybackPlanner.kt`.
//!
//! When a guest taps a track, the guest does not touch its own player:
//! it plans the messages that make the *authority* play that track.
//! The shell sends the returned ops in order (each op becomes one
//! `ControlRequest` / `AddTrackRequest` on the wire).

use crate::messages::{AddTrackMode, ControlAction};
use crate::models::{TogetherRoomState, TogetherTrack};

/// One planned step for the guest to send to the authority.
#[derive(Clone, Debug, PartialEq)]
pub enum TogetherGuestOp {
    /// Send a `ControlRequest` with this action.
    Control(ControlAction),
    /// Send an `AddTrackRequest` with this track and mode.
    AddTrack {
        /// Track to add.
        track: TogetherTrack,
        /// Where to add it.
        mode: AddTrackMode,
    },
}

/// Plan the messages for "play this track now" as a guest
/// (`TogetherGuestPlaybackPlanner.planPlayTrackNow`).
///
/// Returns an empty list when guests may not control playback, the
/// track id is blank, or the track is neither in the host queue nor
/// addable.
#[must_use]
pub fn plan_play_track_now(
    room_state: &TogetherRoomState,
    track: &TogetherTrack,
    position_ms: i64,
    play_when_ready: bool,
) -> Vec<TogetherGuestOp> {
    if !room_state.settings.allow_guests_to_control_playback {
        return Vec::new();
    }
    let track_id = track.id.trim();
    if track_id.is_empty() {
        return Vec::new();
    }

    let should_request_play = play_when_ready && !room_state.is_playing;
    let safe_pos = position_ms.max(0);

    let exists_in_host_queue = room_state.queue.iter().any(|t| t.id == track_id);
    if exists_in_host_queue {
        let mut ops = vec![TogetherGuestOp::Control(ControlAction::SeekToTrack {
            track_id: track_id.to_owned(),
            position_ms: safe_pos,
        })];
        if should_request_play {
            ops.push(TogetherGuestOp::Control(ControlAction::Play));
        }
        return ops;
    }

    if room_state.settings.allow_guests_to_add_tracks {
        let mut ops = vec![
            TogetherGuestOp::AddTrack {
                track: TogetherTrack {
                    id: track_id.to_owned(),
                    ..track.clone()
                },
                mode: AddTrackMode::PlayNext,
            },
            TogetherGuestOp::Control(ControlAction::SeekToTrack {
                track_id: track_id.to_owned(),
                position_ms: 0,
            }),
        ];
        if should_request_play {
            ops.push(TogetherGuestOp::Control(ControlAction::Play));
        }
        return ops;
    }

    Vec::new()
}
