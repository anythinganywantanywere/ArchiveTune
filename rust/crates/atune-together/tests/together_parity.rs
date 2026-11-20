#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]
// Tests may unwrap/index/panic; production code must not (AGENT.md §6).

use std::time::Duration;

use atune_together::error::TogetherError;
use atune_together::json::{decode_message, encode_message};
use atune_together::messages::{
    AddTrackMode, AddTrackRequest, ClientHello, ControlAction, ControlRequest, HeartbeatPing,
    HeartbeatPong, JoinDecision, RoomStateMessage, ServerError, ServerRole, ServerWelcome,
};
use atune_together::online::error_message_from_response;
use atune_together::ws::connection_failure_message;
use atune_together::{
    echo_suppression_until, is_ipv4_address, is_stale_room_state, monotonic_ms,
    needs_queue_rebuild, online_websocket_url_or_null, parse_endpoint_source_text,
    plan_play_track_now, should_seek_for_drift, target_position_ms, TogetherClient,
    TogetherClientEvent, TogetherClock, TogetherGuestOp, TogetherJoinInfo, TogetherLink,
    TogetherMessage, TogetherOnlineHost, TogetherParticipant, TogetherRoomSettings,
    TogetherRoomState, TogetherServer, TogetherServerEvent, TogetherTrack,
    TOGETHER_PROTOCOL_VERSION,
};

// ---------------------------------------------------------------------------
// Protocol round-trips (byte-exact JSON, Kotlin declaration order)
// ---------------------------------------------------------------------------

fn default_settings_json() -> &'static str {
    r#"{"allowGuestsToAddTracks":true,"allowGuestsToControlPlayback":false,"requireHostApprovalToJoin":false}"#
}

fn room_state() -> TogetherRoomState {
    TogetherRoomState {
        session_id: "s1".to_owned(),
        host_id: "host".to_owned(),
        queue: vec![TogetherTrack {
            id: "t1".to_owned(),
            title: "Song".to_owned(),
            artists: vec!["A".to_owned()],
            duration_sec: 200,
            thumbnail_url: Some("http://x".to_owned()),
        }],
        queue_hash: "abc".to_owned(),
        current_index: 0,
        is_playing: true,
        position_ms: 1000,
        ..Default::default()
    }
}

#[test]
fn protocol_round_trips_byte_exact() {
    let cases: Vec<(TogetherMessage, String)> = vec![
        (
            TogetherMessage::ClientHello(ClientHello {
                protocol_version: 1,
                session_id: "s1".to_owned(),
                session_key: "k1".to_owned(),
                client_id: "c1".to_owned(),
                display_name: "Alice".to_owned(),
            }),
            r#"{"type":"client_hello","protocolVersion":1,"sessionId":"s1","sessionKey":"k1","clientId":"c1","displayName":"Alice"}"#.to_owned(),
        ),
        (
            TogetherMessage::ServerWelcome(ServerWelcome {
                protocol_version: 1,
                session_id: "s1".to_owned(),
                participant_id: "p1".to_owned(),
                role: ServerRole::Guest,
                is_pending: false,
                settings: TogetherRoomSettings::default(),
            }),
            format!(
                r#"{{"type":"server_welcome","protocolVersion":1,"sessionId":"s1","participantId":"p1","role":"GUEST","isPending":false,"settings":{}}}"#,
                default_settings_json()
            ),
        ),
        (
            TogetherMessage::ServerError(ServerError {
                session_id: Some("s1".to_owned()),
                message: "Invalid session".to_owned(),
                code: Some("BAD".to_owned()),
            }),
            r#"{"type":"server_error","sessionId":"s1","message":"Invalid session","code":"BAD"}"#.to_owned(),
        ),
        (
            TogetherMessage::ServerError(ServerError {
                session_id: None,
                message: "x".to_owned(),
                code: None,
            }),
            r#"{"type":"server_error","message":"x"}"#.to_owned(),
        ),
        (
            TogetherMessage::RoomState(RoomStateMessage {
                state: room_state(),
            }),
            format!(
                r#"{{"type":"room_state","state":{{"sessionId":"s1","hostId":"host","participants":[],"settings":{},"queue":[{{"id":"t1","title":"Song","artists":["A"],"durationSec":200,"thumbnailUrl":"http://x"}}],"queueHash":"abc","currentIndex":0,"isPlaying":true,"positionMs":1000,"repeatMode":0,"shuffleEnabled":false,"sentAtElapsedRealtimeMs":0}}}}"#,
                default_settings_json()
            ),
        ),
        (
            TogetherMessage::ControlRequest(ControlRequest {
                session_id: "s1".to_owned(),
                participant_id: "p1".to_owned(),
                action: ControlAction::Play,
            }),
            r#"{"type":"control_request","sessionId":"s1","participantId":"p1","action":{"type":"play"}}"#.to_owned(),
        ),
        (
            TogetherMessage::ControlRequest(ControlRequest {
                session_id: "s1".to_owned(),
                participant_id: "p1".to_owned(),
                action: ControlAction::SeekTo { position_ms: 1234 },
            }),
            r#"{"type":"control_request","sessionId":"s1","participantId":"p1","action":{"type":"seek_to","positionMs":1234}}"#.to_owned(),
        ),
        (
            TogetherMessage::ControlRequest(ControlRequest {
                session_id: "s1".to_owned(),
                participant_id: "p1".to_owned(),
                action: ControlAction::SeekToIndex {
                    index: 2,
                    position_ms: 0,
                },
            }),
            r#"{"type":"control_request","sessionId":"s1","participantId":"p1","action":{"type":"seek_to_index","index":2,"positionMs":0}}"#.to_owned(),
        ),
        (
            TogetherMessage::ControlRequest(ControlRequest {
                session_id: "s1".to_owned(),
                participant_id: "p1".to_owned(),
                action: ControlAction::SeekToTrack {
                    track_id: "t1".to_owned(),
                    position_ms: 0,
                },
            }),
            r#"{"type":"control_request","sessionId":"s1","participantId":"p1","action":{"type":"seek_to_track","trackId":"t1","positionMs":0}}"#.to_owned(),
        ),
        (
            TogetherMessage::ControlRequest(ControlRequest {
                session_id: "s1".to_owned(),
                participant_id: "p1".to_owned(),
                action: ControlAction::SetRepeatMode { repeat_mode: 2 },
            }),
            r#"{"type":"control_request","sessionId":"s1","participantId":"p1","action":{"type":"set_repeat_mode","repeatMode":2}}"#.to_owned(),
        ),
        (
            TogetherMessage::ControlRequest(ControlRequest {
                session_id: "s1".to_owned(),
                participant_id: "p1".to_owned(),
                action: ControlAction::SetShuffleEnabled {
                    shuffle_enabled: true,
                },
            }),
            r#"{"type":"control_request","sessionId":"s1","participantId":"p1","action":{"type":"set_shuffle_enabled","shuffleEnabled":true}}"#.to_owned(),
        ),
        (
            TogetherMessage::AddTrackRequest(AddTrackRequest {
                session_id: "s1".to_owned(),
                participant_id: "p1".to_owned(),
                track: TogetherTrack {
                    id: "t1".to_owned(),
                    title: "Song".to_owned(),
                    artists: vec![],
                    duration_sec: -1,
                    thumbnail_url: None,
                },
                mode: AddTrackMode::PlayNext,
            }),
            r#"{"type":"add_track_request","sessionId":"s1","participantId":"p1","track":{"id":"t1","title":"Song","artists":[],"durationSec":-1},"mode":"PLAY_NEXT"}"#.to_owned(),
        ),
        (
            TogetherMessage::JoinDecision(JoinDecision {
                session_id: "s1".to_owned(),
                participant_id: "p1".to_owned(),
                approved: true,
            }),
            r#"{"type":"join_decision","sessionId":"s1","participantId":"p1","approved":true}"#.to_owned(),
        ),
        (
            TogetherMessage::HeartbeatPing(HeartbeatPing {
                session_id: "s1".to_owned(),
                ping_id: 7,
                client_elapsed_realtime_ms: 12345,
            }),
            r#"{"type":"heartbeat_ping","sessionId":"s1","pingId":7,"clientElapsedRealtimeMs":12345}"#.to_owned(),
        ),
        (
            TogetherMessage::HeartbeatPong(HeartbeatPong {
                session_id: "s1".to_owned(),
                ping_id: 7,
                client_elapsed_realtime_ms: 12345,
                server_elapsed_realtime_ms: 54321,
            }),
            r#"{"type":"heartbeat_pong","sessionId":"s1","pingId":7,"clientElapsedRealtimeMs":12345,"serverElapsedRealtimeMs":54321}"#.to_owned(),
        ),
    ];
    for (message, expected) in cases {
        let encoded = encode_message(&message).unwrap();
        assert_eq!(encoded, expected, "encode {message:?}");
        let decoded = decode_message(&encoded).unwrap();
        assert_eq!(decoded, message, "round-trip {expected}");
    }
}

#[test]
fn protocol_decode_is_lenient_about_unknown_keys_and_missing_defaults() {
    // Unknown keys are ignored (ignoreUnknownKeys = true).
    let decoded = decode_message(
        r#"{"type":"client_hello","protocolVersion":1,"sessionId":"s1","sessionKey":"k1","clientId":"c1","displayName":"Alice","futureField":42}"#,
    )
    .unwrap();
    assert!(matches!(decoded, TogetherMessage::ClientHello(_)));

    // Missing defaulted fields fall back to the Kotlin defaults.
    let decoded =
        decode_message(r#"{"type":"room_state","state":{"sessionId":"s1","hostId":"host"}}"#)
            .unwrap();
    if let TogetherMessage::RoomState(msg) = decoded {
        assert_eq!(msg.state.settings, TogetherRoomSettings::default());
        assert!(msg.state.queue.is_empty());
        assert_eq!(msg.state.queue_hash, "");
        assert!(!msg.state.is_playing);
    } else {
        panic!("expected RoomState, got {decoded:?}");
    }

    // Unknown `type` is an error.
    assert!(decode_message(r#"{"type":"nope"}"#).is_err());
    // Not JSON at all is an error.
    assert!(decode_message("hello").is_err());
    // A known type with a missing required field is an error.
    assert!(decode_message(r#"{"type":"client_hello","sessionId":"s1"}"#).is_err());
}

// ---------------------------------------------------------------------------
// Clock
// ---------------------------------------------------------------------------

#[test]
fn clock_first_sample_is_taken_as_is_and_ewma_blends_later_samples() {
    let mut clock = TogetherClock::new();
    // rtt = 100, mid = 1050, offset = 5000 - 1050 = 3950.
    let snap = clock.on_pong(1000, 1100, 5000);
    assert_eq!(snap.estimated_offset_ms, 3950);
    assert_eq!(snap.estimated_rtt_ms, 100);

    // Second sample: rtt = 100 again, new offset = 4000 (|4000| > 1500
    // -> alpha 0.6): offset = 3950 + 50 * 0.6 = 3980; rtt unchanged.
    let snap = clock.on_pong(2000, 2100, 6050);
    assert_eq!(snap.estimated_offset_ms, 3980);
    assert_eq!(snap.estimated_rtt_ms, 100);

    // Third sample: new offset 100 (alpha 0.2):
    // offset = 3980 + (100 - 3980) * 0.2 = 3980 - 776 = 3204.
    let snap = clock.on_pong(3000, 3100, 3150);
    assert_eq!(snap.estimated_offset_ms, 3204);
}

#[test]
fn clock_clamps_negative_rtt_and_uses_integer_half_rtt() {
    let mut clock = TogetherClock::new();
    // received < sent: rtt clamps to 0, mid = sent.
    let snap = clock.on_pong(1000, 900, 2000);
    assert_eq!(snap.estimated_rtt_ms, 0);
    assert_eq!(snap.estimated_offset_ms, 1000);

    // Odd rtt 101 -> rtt / 2 = 50 (integer division, Kotlin `rtt / 2L`).
    let mut clock = TogetherClock::new();
    let snap = clock.on_pong(1000, 1101, 5050);
    assert_eq!(snap.estimated_rtt_ms, 101);
    assert_eq!(snap.estimated_offset_ms, 4000);
}

// ---------------------------------------------------------------------------
// Guest planner
// ---------------------------------------------------------------------------

fn planner_state() -> TogetherRoomState {
    TogetherRoomState {
        session_id: "s1".to_owned(),
        host_id: "host".to_owned(),
        settings: TogetherRoomSettings {
            allow_guests_to_add_tracks: true,
            allow_guests_to_control_playback: true,
            require_host_approval_to_join: false,
        },
        queue: vec![TogetherTrack {
            id: "t1".to_owned(),
            title: "One".to_owned(),
            artists: vec![],
            duration_sec: 100,
            thumbnail_url: None,
        }],
        is_playing: false,
        ..Default::default()
    }
}

fn track(id: &str) -> TogetherTrack {
    TogetherTrack {
        id: id.to_owned(),
        title: id.to_owned(),
        artists: vec![],
        duration_sec: 100,
        thumbnail_url: None,
    }
}

#[test]
fn planner_covers_all_branches() {
    let state = planner_state();

    // Track already in the host queue: seek + play.
    let ops = plan_play_track_now(&state, &track("t1"), 5000, true);
    assert_eq!(
        ops,
        vec![
            TogetherGuestOp::Control(ControlAction::SeekToTrack {
                track_id: "t1".to_owned(),
                position_ms: 5000
            }),
            TogetherGuestOp::Control(ControlAction::Play),
        ]
    );

    // Track already in the queue, already playing: seek only.
    let mut playing = state.clone();
    playing.is_playing = true;
    let ops = plan_play_track_now(&playing, &track("t1"), 5000, true);
    assert_eq!(
        ops,
        vec![TogetherGuestOp::Control(ControlAction::SeekToTrack {
            track_id: "t1".to_owned(),
            position_ms: 5000
        })]
    );

    // New track, adding allowed: add + seek(0) + play.
    let ops = plan_play_track_now(&state, &track("t2"), 5000, true);
    assert_eq!(ops.len(), 3);
    assert!(matches!(
        ops[0],
        TogetherGuestOp::AddTrack {
            mode: AddTrackMode::PlayNext,
            ..
        }
    ));
    assert_eq!(
        ops[1],
        TogetherGuestOp::Control(ControlAction::SeekToTrack {
            track_id: "t2".to_owned(),
            position_ms: 0
        })
    );
    assert_eq!(ops[2], TogetherGuestOp::Control(ControlAction::Play));

    // Guests may not control playback: empty.
    let mut no_control = state.clone();
    no_control.settings.allow_guests_to_control_playback = false;
    assert!(plan_play_track_now(&no_control, &track("t1"), 0, true).is_empty());

    // New track, adding disallowed: empty.
    let mut no_add = state.clone();
    no_add.settings.allow_guests_to_add_tracks = false;
    assert!(plan_play_track_now(&no_add, &track("t2"), 0, true).is_empty());

    // Blank track id (after trim): empty. Negative position clamps to 0.
    assert!(plan_play_track_now(&state, &track("  "), 0, true).is_empty());
    let ops = plan_play_track_now(&state, &track("t1"), -50, false);
    assert_eq!(
        ops,
        vec![TogetherGuestOp::Control(ControlAction::SeekToTrack {
            track_id: "t1".to_owned(),
            position_ms: 0
        })]
    );
}

// ---------------------------------------------------------------------------
// Links
// ---------------------------------------------------------------------------

#[test]
fn link_round_trip_and_all_three_shapes() {
    let info = TogetherJoinInfo {
        host: "192.168.1.5".to_owned(),
        port: 42117,
        session_id: "s1".to_owned(),
        session_key: "k+ey/1=2".to_owned(),
    };
    // Deep link round-trips, including form-encoding of the key.
    let link = TogetherLink::encode(&info);
    assert_eq!(
        link,
        "archivetune://together?host=192.168.1.5&port=42117&sid=s1&key=k%2Bey%2F1%3D2"
    );
    assert_eq!(TogetherLink::decode(&link), Some(info.clone()));
    assert_eq!(info.to_websocket_url(), "ws://192.168.1.5:42117/together");

    // WebSocket URL, explicit port.
    assert_eq!(
        TogetherLink::decode("ws://192.168.1.5:42117/together?sid=s1&key=k1"),
        Some(TogetherJoinInfo {
            host: "192.168.1.5".to_owned(),
            port: 42117,
            session_id: "s1".to_owned(),
            session_key: "k1".to_owned(),
        })
    );
    // Default ports: ws/http -> 80, wss/https -> 443.
    assert_eq!(
        TogetherLink::decode("ws://example.com/together?sid=s&key=k").map(|i| i.port),
        Some(80)
    );
    assert_eq!(
        TogetherLink::decode("wss://example.com/together?sid=s&key=k").map(|i| i.port),
        Some(443)
    );
    assert_eq!(
        TogetherLink::decode("https://example.com/together?sid=s&key=k").map(|i| i.port),
        Some(443)
    );

    // Compact form, whitespace-tolerant.
    assert_eq!(
        TogetherLink::decode("192.168.1.5 | 42117 | s1 | k1"),
        Some(TogetherJoinInfo {
            host: "192.168.1.5".to_owned(),
            port: 42117,
            session_id: "s1".to_owned(),
            session_key: "k1".to_owned(),
        })
    );
}

#[test]
fn link_rejects_invalid_input() {
    for raw in [
        "",
        "   ",
        "archivetune://other?host=h&port=1&sid=s&key=k",
        "archivetune://together?host=h&port=1&sid=s",
        "archivetune://together?host=&port=1&sid=s&key=k",
        "archivetune://together?host=h&port=0&sid=s&key=k",
        "archivetune://together?host=h&port=70000&sid=s&key=k",
        "archivetune://together?host=h&port=abc&sid=s&key=k",
        "ws://example.com/together?sid=s",
        "h|42117|s",
        "h|0|s|k",
        "h|42117||k",
    ] {
        assert_eq!(TogetherLink::decode(raw), None, "input {raw:?}");
    }
}

// ---------------------------------------------------------------------------
// Playback sync
// ---------------------------------------------------------------------------

#[test]
fn sync_rules() {
    // Staleness: older-or-equal sentAt is stale (unless forced or 0).
    assert!(!is_stale_room_state(100, 90, false));
    assert!(is_stale_room_state(90, 100, false));
    assert!(is_stale_room_state(100, 100, false));
    assert!(!is_stale_room_state(90, 100, true));
    assert!(!is_stale_room_state(0, 100, false));
    assert!(!is_stale_room_state(100, 0, false));

    assert_eq!(echo_suppression_until(1000), 1700);

    // Paused: broadcast position as-is.
    assert_eq!(
        target_position_ms(1000, false, 5000, false, Some(100), 6000),
        1000
    );
    // LAN playing: age = now - (sentAt + offset), clamped 0..5000.
    assert_eq!(
        target_position_ms(1000, true, 5000, false, Some(100), 5600),
        1500
    );
    assert_eq!(
        target_position_ms(1000, true, 5000, false, Some(100), 99_000),
        6000
    );
    // Online playing: fixed 350 ms delivery estimate.
    assert_eq!(target_position_ms(1000, true, 5000, true, None, 6000), 1350);

    // Queue rebuild: hash wins when non-blank, else id lists.
    let ids = vec!["a".to_owned(), "b".to_owned()];
    assert!(!needs_queue_rebuild("", &[], "", &[]));
    assert!(needs_queue_rebuild("h1", &ids, "h2", &ids));
    assert!(!needs_queue_rebuild("h1", &ids, "h1", &ids));
    assert!(needs_queue_rebuild("", &ids, "", &["a".to_owned()]));
    assert!(!needs_queue_rebuild("", &ids, "", &ids));

    // Seek thresholds: paused 150, LAN 700, online 1200 (strict >).
    assert!(should_seek_for_drift(0, 151, false, false));
    assert!(!should_seek_for_drift(0, 150, false, false));
    assert!(should_seek_for_drift(0, 701, true, false));
    assert!(!should_seek_for_drift(0, 700, true, false));
    assert!(should_seek_for_drift(0, 1201, true, true));
    assert!(!should_seek_for_drift(0, 1200, true, true));
}

// ---------------------------------------------------------------------------
// Online endpoint helpers + API error mapping + failure messages
// ---------------------------------------------------------------------------

#[test]
fn online_endpoint_pure_functions() {
    assert_eq!(
        parse_endpoint_source_text("\n  https://relay.example.com/  \nsecond line\n"),
        Some("https://relay.example.com".to_owned())
    );
    assert_eq!(parse_endpoint_source_text("ftp://x"), None);
    assert_eq!(parse_endpoint_source_text("not a url"), None);
    assert_eq!(parse_endpoint_source_text("   \n\n"), None);

    assert_eq!(
        online_websocket_url_or_null(
            "wss://relay.example.com/together/ws",
            "https://relay.example.com"
        ),
        Some("wss://relay.example.com/together/ws".to_owned())
    );
    // Localhost in the provided URL -> derived from the base URL.
    assert_eq!(
        online_websocket_url_or_null("ws://localhost:9/together/ws", "https://relay.example.com"),
        Some("wss://relay.example.com/v1/together/ws".to_owned())
    );
    // Base host is an IP, provided host is a name -> derived.
    assert_eq!(
        online_websocket_url_or_null(
            "wss://relay.example.com/together/ws",
            "http://10.0.0.1:8080"
        ),
        Some("ws://10.0.0.1:8080/v1/together/ws".to_owned())
    );
    // Relative path is joined onto the base URL.
    assert_eq!(
        online_websocket_url_or_null("/together/ws", "https://example.com/api"),
        Some("wss://example.com/api/together/ws".to_owned())
    );
    // Bare host gets ws:// (wss:// for an https base).
    assert_eq!(
        online_websocket_url_or_null("relay.example.com/ws", "https://example.com"),
        Some("wss://relay.example.com/ws".to_owned())
    );

    assert!(is_ipv4_address("10.0.0.1"));
    assert!(!is_ipv4_address("01.2.3.4"));
    assert!(!is_ipv4_address("256.1.1.1"));
    assert!(!is_ipv4_address("example.com"));
    assert!(!is_ipv4_address("1.2.3"));

    assert_eq!(error_message_from_response(400, ""), "Bad request");
    assert_eq!(error_message_from_response(401, ""), "Unauthorized");
    assert_eq!(error_message_from_response(403, ""), "Forbidden");
    assert_eq!(error_message_from_response(404, ""), "Session not found");
    assert_eq!(
        error_message_from_response(429, ""),
        "Too many requests, please try again later"
    );
    assert_eq!(error_message_from_response(500, ""), "Server error (500)");
    assert_eq!(
        error_message_from_response(418, ""),
        "Unexpected response (418)"
    );
    assert_eq!(
        error_message_from_response(400, r#"{"error":"Custom msg"}"#),
        "Custom msg"
    );
    assert_eq!(
        error_message_from_response(400, r#"{"error":"   "}"#),
        "Bad request"
    );
}

#[test]
fn connection_failure_messages() {
    assert_eq!(
        connection_failure_message(&TogetherError::Timeout(Duration::from_secs(15))),
        "Connection failed: Connection timed out"
    );
    assert_eq!(
        connection_failure_message(&TogetherError::WebSocket(
            "Connection refused (os error 111)".to_owned()
        )),
        "Connection failed: Connection refused"
    );
    assert_eq!(
        connection_failure_message(&TogetherError::WebSocket(
            "failed to lookup address information: Name or service not known".to_owned()
        )),
        "Connection failed: Server not found"
    );
    assert_eq!(
        connection_failure_message(&TogetherError::InvalidArgument(
            "invalid ws scheme".to_owned()
        )),
        "Connection failed: Invalid server websocket URL"
    );
    assert_eq!(
        connection_failure_message(&TogetherError::WebSocket("boom".to_owned())),
        "Connection failed: boom"
    );
}

#[test]
fn monotonic_clock_moves_forward() {
    let a = monotonic_ms();
    std::thread::sleep(Duration::from_millis(5));
    assert!(monotonic_ms() > a);
    assert_eq!(TOGETHER_PROTOCOL_VERSION, 1);
}

// ---------------------------------------------------------------------------
// In-process integration: real server + real clients on localhost
// ---------------------------------------------------------------------------

async fn recv_client_event(
    rx: &mut tokio::sync::mpsc::Receiver<TogetherClientEvent>,
    what: &str,
) -> TogetherClientEvent {
    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for client {what}"))
        .unwrap_or_else(|| panic!("client channel closed waiting for {what}"))
}

async fn recv_server_event(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<TogetherServerEvent>,
    what: &str,
) -> TogetherServerEvent {
    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for server {what}"))
        .unwrap_or_else(|| panic!("server channel closed waiting for {what}"))
}

fn test_join_info(port: u16, session_id: &str, session_key: &str) -> TogetherJoinInfo {
    TogetherJoinInfo {
        host: "127.0.0.1".to_owned(),
        port,
        session_id: session_id.to_owned(),
        session_key: session_key.to_owned(),
    }
}

fn test_room_state(session_id: &str) -> TogetherRoomState {
    TogetherRoomState {
        session_id: session_id.to_owned(),
        host_id: "host".to_owned(),
        queue: vec![track("t1"), track("t2")],
        queue_hash: "h".to_owned(),
        current_index: 0,
        is_playing: true,
        position_ms: 1000,
        sent_at_elapsed_realtime_ms: monotonic_ms(),
        ..Default::default()
    }
}

#[tokio::test]
async fn lan_handshake_broadcast_and_heartbeat() {
    let (server, mut server_rx) =
        TogetherServer::new("s1", "k1", "Alice", TogetherRoomSettings::default());
    let addr = server.start("127.0.0.1:0".parse().unwrap()).await.unwrap();

    let (client, mut client_rx) = TogetherClient::new(None, None);
    client
        .connect(test_join_info(addr.port(), "s1", "k1"), "Bob")
        .await;

    // Welcome on the client, join on the server.
    let event = recv_client_event(&mut client_rx, "welcome").await;
    let welcome = match event {
        TogetherClientEvent::Welcome { welcome } => welcome,
        other => panic!("expected Welcome, got {other:?}"),
    };
    assert_eq!(welcome.session_id, "s1");
    assert!(!welcome.is_pending);
    assert_eq!(welcome.role, ServerRole::Guest);
    let self_id = welcome.participant_id.clone();
    assert_eq!(
        client.self_participant_id().await.as_deref(),
        Some(self_id.as_str())
    );

    let event = recv_server_event(&mut server_rx, "participant joined").await;
    match event {
        TogetherServerEvent::ParticipantJoined { participant } => {
            assert_eq!(participant.id, self_id);
            assert_eq!(participant.name, "Bob");
        }
        other => panic!("expected ParticipantJoined, got {other:?}"),
    }

    // Broadcast from the host reaches the guest.
    server.broadcast_room_state(&test_room_state("s1")).await;
    let event = recv_client_event(&mut client_rx, "room state").await;
    match event {
        TogetherClientEvent::RoomState { state } => {
            assert_eq!(state.session_id, "s1");
            assert_eq!(state.queue.len(), 2);
            assert_eq!(state.participants.len(), 2); // host + guest
            assert_eq!(state.participants[0].id, "host");
            assert!(state.participants[0].is_host);
        }
        other => panic!("expected RoomState, got {other:?}"),
    }
    // The server snapshot also knows both participants.
    assert_eq!(server.current_participants().await.len(), 2);

    // Heartbeat round-trip updates the pong with the server clock.
    client.send_heartbeat("s1", 7, 1000).await;
    let event = recv_client_event(&mut client_rx, "pong").await;
    match event {
        TogetherClientEvent::HeartbeatPong {
            pong,
            received_at_elapsed_realtime_ms,
        } => {
            assert_eq!(pong.ping_id, 7);
            assert_eq!(pong.client_elapsed_realtime_ms, 1000);
            assert!(pong.server_elapsed_realtime_ms > 0);
            assert!(received_at_elapsed_realtime_ms > 0);
        }
        other => panic!("expected HeartbeatPong, got {other:?}"),
    }

    client.disconnect().await;
    server.stop().await;
}

#[tokio::test]
async fn lan_wrong_key_is_rejected_with_server_issue() {
    let (server, _server_rx) =
        TogetherServer::new("s1", "k1", "Alice", TogetherRoomSettings::default());
    let addr = server.start("127.0.0.1:0".parse().unwrap()).await.unwrap();

    let (client, mut client_rx) = TogetherClient::new(None, None);
    client
        .connect(test_join_info(addr.port(), "s1", "WRONG"), "Bob")
        .await;
    let event = recv_client_event(&mut client_rx, "server issue").await;
    match event {
        TogetherClientEvent::ServerIssue { message, .. } => {
            assert_eq!(message, "Invalid session");
        }
        other => panic!("expected ServerIssue, got {other:?}"),
    }
    assert_eq!(
        recv_client_event(&mut client_rx, "disconnect").await,
        TogetherClientEvent::Disconnected
    );
    server.stop().await;
}

#[tokio::test]
async fn lan_wrong_path_is_rejected_at_handshake() {
    let (server, _server_rx) =
        TogetherServer::new("s1", "k1", "Alice", TogetherRoomSettings::default());
    let addr = server.start("127.0.0.1:0".parse().unwrap()).await.unwrap();
    let url = format!("ws://127.0.0.1:{}/other", addr.port());
    assert!(atune_together::ws::connect_ws(&url, None).await.is_err());
    server.stop().await;
}

#[tokio::test]
async fn lan_approval_flow_reject_then_approve() {
    let settings = TogetherRoomSettings {
        require_host_approval_to_join: true,
        ..Default::default()
    };
    let (server, mut server_rx) = TogetherServer::new("s1", "k1", "Alice", settings);
    let addr = server.start("127.0.0.1:0".parse().unwrap()).await.unwrap();

    // Guest 1: pending, then rejected.
    let (guest1, mut guest1_rx) = TogetherClient::new(None, None);
    guest1
        .connect(test_join_info(addr.port(), "s1", "k1"), "Bob")
        .await;
    let event = recv_client_event(&mut guest1_rx, "welcome").await;
    let guest1_id = match event {
        TogetherClientEvent::Welcome { welcome } => {
            assert!(welcome.is_pending);
            welcome.participant_id
        }
        other => panic!("expected Welcome, got {other:?}"),
    };
    let event = recv_server_event(&mut server_rx, "join requested").await;
    match event {
        TogetherServerEvent::JoinRequested { participant } => {
            assert_eq!(participant.id, guest1_id);
            assert!(participant.is_pending);
        }
        other => panic!("expected JoinRequested, got {other:?}"),
    }

    // Pending guests get a scrubbed room state (empty queue).
    server.broadcast_room_state(&test_room_state("s1")).await;
    let event = recv_client_event(&mut guest1_rx, "scrubbed room state").await;
    match event {
        TogetherClientEvent::RoomState { state } => {
            assert!(state.queue.is_empty());
            assert_eq!(state.queue_hash, "");
            assert!(!state.is_playing);
            assert_eq!(state.position_ms, 0);
        }
        other => panic!("expected RoomState, got {other:?}"),
    }

    assert!(server.approve_participant(&guest1_id, false).await);
    let event = recv_client_event(&mut guest1_rx, "join decision").await;
    match event {
        TogetherClientEvent::JoinDecision { decision } => {
            assert!(!decision.approved);
        }
        other => panic!("expected JoinDecision, got {other:?}"),
    }
    // Kotlin emits both: "Not approved" from approveParticipant and
    // "Disconnected" from the connection's finally block.
    let event = recv_server_event(&mut server_rx, "left (not approved)").await;
    assert_eq!(
        event,
        TogetherServerEvent::ParticipantLeft {
            participant_id: guest1_id.clone(),
            reason: Some("Not approved".to_owned()),
        }
    );
    let event = recv_server_event(&mut server_rx, "left (disconnected)").await;
    assert_eq!(
        event,
        TogetherServerEvent::ParticipantLeft {
            participant_id: guest1_id,
            reason: Some("Disconnected".to_owned()),
        }
    );

    // Guest 2: pending, then approved.
    let (guest2, mut guest2_rx) = TogetherClient::new(None, None);
    guest2
        .connect(test_join_info(addr.port(), "s1", "k1"), "Carol")
        .await;
    let event = recv_client_event(&mut guest2_rx, "welcome").await;
    let guest2_id = match event {
        TogetherClientEvent::Welcome { welcome } => welcome.participant_id,
        other => panic!("expected Welcome, got {other:?}"),
    };
    assert_eq!(
        recv_server_event(&mut server_rx, "join requested 2").await,
        TogetherServerEvent::JoinRequested {
            participant: TogetherParticipant {
                id: guest2_id.clone(),
                name: "Carol".to_owned(),
                is_host: false,
                is_pending: true,
                is_connected: true,
            }
        }
    );
    assert!(server.approve_participant(&guest2_id, true).await);
    let event = recv_client_event(&mut guest2_rx, "join decision 2").await;
    match event {
        TogetherClientEvent::JoinDecision { decision } => assert!(decision.approved),
        other => panic!("expected JoinDecision, got {other:?}"),
    }
    assert_eq!(
        recv_server_event(&mut server_rx, "participant joined").await,
        TogetherServerEvent::ParticipantJoined {
            participant: TogetherParticipant {
                id: guest2_id,
                name: "Carol".to_owned(),
                is_host: false,
                is_pending: false,
                is_connected: true,
            }
        }
    );
    // Approving a non-pending participant is a no-op.
    assert!(!server.approve_participant("nobody", true).await);

    guest1.disconnect().await;
    guest2.disconnect().await;
    server.stop().await;
}

#[tokio::test]
async fn lan_host_transfer_and_authority_forwarding() {
    let (server, mut server_rx) =
        TogetherServer::new("s1", "k1", "Alice", TogetherRoomSettings::default());
    let addr = server.start("127.0.0.1:0".parse().unwrap()).await.unwrap();

    let (guest_a, mut guest_a_rx) = TogetherClient::new(None, None);
    guest_a
        .connect(test_join_info(addr.port(), "s1", "k1"), "Ana")
        .await;
    let guest_a_id = match recv_client_event(&mut guest_a_rx, "welcome A").await {
        TogetherClientEvent::Welcome { welcome } => welcome.participant_id,
        other => panic!("expected Welcome, got {other:?}"),
    };
    assert!(matches!(
        recv_server_event(&mut server_rx, "joined A").await,
        TogetherServerEvent::ParticipantJoined { .. }
    ));

    let (guest_b, mut guest_b_rx) = TogetherClient::new(None, None);
    guest_b
        .connect(test_join_info(addr.port(), "s1", "k1"), "Ben")
        .await;
    let guest_b_id = match recv_client_event(&mut guest_b_rx, "welcome B").await {
        TogetherClientEvent::Welcome { welcome } => welcome.participant_id,
        other => panic!("expected Welcome, got {other:?}"),
    };
    assert!(matches!(
        recv_server_event(&mut server_rx, "joined B").await,
        TogetherServerEvent::ParticipantJoined { .. }
    ));

    // Before any transfer, a guest control request has no authority
    // to forward to: the server emits ControlRequested for the shell.
    guest_b.request_control("s1", ControlAction::Play).await;
    let event = recv_server_event(&mut server_rx, "control requested").await;
    match event {
        TogetherServerEvent::ControlRequested { request } => {
            assert_eq!(request.participant_id, guest_b_id);
            assert_eq!(request.action, ControlAction::Play);
        }
        other => panic!("expected ControlRequested, got {other:?}"),
    }

    // Transfer the host role to guest A.
    assert!(server.transfer_host_ownership(&guest_a_id).await);
    let event = recv_server_event(&mut server_rx, "host transferred").await;
    assert_eq!(
        event,
        TogetherServerEvent::HostTransferred {
            participant_id: guest_a_id.clone()
        }
    );
    for rx in [&mut guest_a_rx, &mut guest_b_rx] {
        match recv_client_event(rx, "host transferred").await {
            TogetherClientEvent::HostTransferred { transfer } => {
                assert_eq!(transfer.participant_id, guest_a_id);
            }
            other => panic!("expected HostTransferred, got {other:?}"),
        }
    }

    // Now guest A is the authority: its room state is broadcast.
    guest_a.send_room_state(test_room_state("s1")).await;
    let event = recv_server_event(&mut server_rx, "room state received").await;
    match event {
        TogetherServerEvent::RoomStateReceived { state } => {
            assert_eq!(state.host_id, guest_a_id);
        }
        other => panic!("expected RoomStateReceived, got {other:?}"),
    }
    let event = recv_client_event(&mut guest_b_rx, "room state").await;
    match event {
        TogetherClientEvent::RoomState { state } => {
            assert_eq!(state.host_id, guest_a_id);
            assert_eq!(state.queue.len(), 2);
        }
        other => panic!("expected RoomState, got {other:?}"),
    }
    // The broadcast goes to every connected client, including the
    // authority that sent it.
    let event = recv_client_event(&mut guest_a_rx, "room state echo").await;
    match event {
        TogetherClientEvent::RoomState { state } => {
            assert_eq!(state.host_id, guest_a_id);
        }
        other => panic!("expected RoomState, got {other:?}"),
    }

    // Guest B's control/add-track requests are forwarded to A.
    guest_b.request_control("s1", ControlAction::Pause).await;
    match recv_client_event(&mut guest_a_rx, "control forwarded").await {
        TogetherClientEvent::ControlRequested { request } => {
            assert_eq!(request.participant_id, guest_b_id);
            assert_eq!(request.action, ControlAction::Pause);
        }
        other => panic!("expected ControlRequested, got {other:?}"),
    }
    guest_b
        .request_add_track("s1", track("t9"), AddTrackMode::AddToQueue)
        .await;
    match recv_client_event(&mut guest_a_rx, "add-track forwarded").await {
        TogetherClientEvent::AddTrackRequested { request } => {
            assert_eq!(request.track.id, "t9");
            assert_eq!(request.mode, AddTrackMode::AddToQueue);
        }
        other => panic!("expected AddTrackRequested, got {other:?}"),
    }

    guest_a.disconnect().await;
    guest_b.disconnect().await;
    server.stop().await;
}

#[tokio::test]
async fn lan_server_binds_all_interfaces_like_kotlin() {
    let (server, _rx) = TogetherServer::new("s1", "k1", "Alice", TogetherRoomSettings::default());
    let addr = server.start("0.0.0.0:0".parse().unwrap()).await.unwrap();
    assert!(addr.ip().is_unspecified());
    server.stop().await;
}

#[tokio::test]
async fn connect_to_closed_port_reports_connection_refused() {
    let (client, mut client_rx) = TogetherClient::new(None, None);
    client
        .connect(
            TogetherJoinInfo {
                host: "127.0.0.1".to_owned(),
                port: 1,
                session_id: "s1".to_owned(),
                session_key: "k1".to_owned(),
            },
            "Bob",
        )
        .await;
    let event = recv_client_event(&mut client_rx, "connect error").await;
    match event {
        TogetherClientEvent::Error { message } => {
            assert_eq!(message, "Connection failed: Connection refused");
        }
        other => panic!("expected Error, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// Fake relay: a minimal WebSocket server that speaks the same protocol,
// used to test TogetherOnlineHost and the client's kick/ban handling
// (the LAN server never sends those messages).
// ---------------------------------------------------------------------------

use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::protocol::Message;

struct FakeRelay {
    addr: std::net::SocketAddr,
    /// Text frames received from the peer.
    rx: mpsc::UnboundedReceiver<String>,
    /// Send a text frame to the peer.
    tx: mpsc::UnboundedSender<Message>,
}

async fn start_fake_relay() -> FakeRelay {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let (out_tx, out_rx) = mpsc::unbounded_channel::<Message>();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let ws = tokio_tungstenite::accept_async(stream).await.unwrap();
        let (mut sink, mut incoming) = ws.split();
        let mut out_rx = out_rx;
        loop {
            tokio::select! {
                Some(msg) = out_rx.recv() => {
                    if sink.send(msg).await.is_err() {
                        break;
                    }
                }
                frame = incoming.next() => {
                    match frame {
                        Some(Ok(Message::Text(t))) => {
                            if in_tx.send(t.to_string()).is_err() {
                                break;
                            }
                        }
                        Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                        Some(Ok(_)) => continue,
                    }
                }
            }
        }
    });
    FakeRelay {
        addr,
        rx: in_rx,
        tx: out_tx,
    }
}

async fn relay_recv(relay: &mut FakeRelay, what: &str) -> String {
    tokio::time::timeout(Duration::from_secs(5), relay.rx.recv())
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for relay {what}"))
        .unwrap_or_else(|| panic!("relay channel closed waiting for {what}"))
}

fn relay_send(relay: &FakeRelay, message: &TogetherMessage) {
    let text = encode_message(message).unwrap();
    relay.tx.send(Message::text(text)).unwrap();
}

#[tokio::test]
async fn online_host_against_fake_relay() {
    use atune_together::messages::{JoinRequest, ParticipantLeft};

    let mut relay = start_fake_relay().await;
    let (host, mut host_rx) = TogetherOnlineHost::new(
        "s1",
        "k1",
        "host",
        "Alice",
        TogetherRoomSettings::default(),
        None,
        Some("tok"),
    );
    host.connect(&format!("ws://{}/together", relay.addr)).await;

    // The host hellos with the session key.
    let hello = relay_recv(&mut relay, "hello").await;
    let decoded = decode_message(&hello).unwrap();
    match decoded {
        TogetherMessage::ClientHello(hello) => {
            assert_eq!(hello.session_id, "s1");
            assert_eq!(hello.session_key, "k1");
            assert_eq!(hello.protocol_version, 1);
            assert_eq!(hello.display_name, "Alice");
        }
        other => panic!("expected ClientHello, got {other:?}"),
    }

    // Relay welcomes the host.
    relay_send(
        &relay,
        &TogetherMessage::ServerWelcome(ServerWelcome {
            protocol_version: 1,
            session_id: "s1".to_owned(),
            participant_id: "relay-p1".to_owned(),
            role: ServerRole::Guest,
            is_pending: false,
            settings: TogetherRoomSettings::default(),
        }),
    );

    // A guest asks to join through the relay.
    relay_send(
        &relay,
        &TogetherMessage::JoinRequest(JoinRequest {
            session_id: "s1".to_owned(),
            participant: TogetherParticipant {
                id: "g1".to_owned(),
                name: "Bob".to_owned(),
                is_host: false,
                is_pending: false,
                is_connected: true,
            },
        }),
    );
    let event = recv_server_event(&mut host_rx, "join requested").await;
    match event {
        TogetherServerEvent::JoinRequested { participant } => {
            assert_eq!(participant.id, "g1");
            assert!(participant.is_pending);
        }
        other => panic!("expected JoinRequested, got {other:?}"),
    }

    // Approve: the relay gets JoinDecision(true), the host emits Joined.
    host.approve_participant("g1", true).await;
    let decision = relay_recv(&mut relay, "join decision").await;
    match decode_message(&decision).unwrap() {
        TogetherMessage::JoinDecision(d) => {
            assert_eq!(d.participant_id, "g1");
            assert!(d.approved);
        }
        other => panic!("expected JoinDecision, got {other:?}"),
    }
    assert_eq!(
        recv_server_event(&mut host_rx, "participant joined").await,
        TogetherServerEvent::ParticipantJoined {
            participant: TogetherParticipant {
                id: "g1".to_owned(),
                name: "Bob".to_owned(),
                is_host: false,
                is_pending: false,
                is_connected: true,
            }
        }
    );

    // Broadcast: the relay gets the room state with the host as authority.
    host.broadcast_room_state(&test_room_state("s1")).await;
    let state_msg = relay_recv(&mut relay, "room state").await;
    match decode_message(&state_msg).unwrap() {
        TogetherMessage::RoomState(msg) => {
            assert_eq!(msg.state.host_id, "host");
            assert_eq!(msg.state.queue.len(), 2);
            assert_eq!(msg.state.participants.len(), 2);
            assert_eq!(msg.state.participants[0].id, "host");
            assert_eq!(msg.state.participants[1].id, "g1");
        }
        other => panic!("expected RoomState, got {other:?}"),
    }

    // Kick: the relay gets the Kick message.
    host.kick_participant("g1", Some("nope")).await;
    let kick = relay_recv(&mut relay, "kick").await;
    match decode_message(&kick).unwrap() {
        TogetherMessage::Kick(k) => {
            assert_eq!(k.participant_id, "g1");
            assert_eq!(k.reason.as_deref(), Some("nope"));
        }
        other => panic!("expected Kick, got {other:?}"),
    }

    // The relay reports the guest left; the host emits ParticipantLeft.
    relay_send(
        &relay,
        &TogetherMessage::ParticipantLeft(ParticipantLeft {
            session_id: "s1".to_owned(),
            participant_id: "g1".to_owned(),
            reason: Some("left".to_owned()),
        }),
    );
    assert_eq!(
        recv_server_event(&mut host_rx, "participant left").await,
        TogetherServerEvent::ParticipantLeft {
            participant_id: "g1".to_owned(),
            reason: Some("left".to_owned()),
        }
    );

    // A second guest, rejected: the relay gets JoinDecision(false) and
    // the host emits nothing; the guest stays listed as pending
    // (Kotlin's approve-quirk: rejected guests are only marked
    // not-pending, never removed).
    relay_send(
        &relay,
        &TogetherMessage::JoinRequest(JoinRequest {
            session_id: "s1".to_owned(),
            participant: TogetherParticipant {
                id: "g2".to_owned(),
                name: "Carol".to_owned(),
                is_host: false,
                is_pending: false,
                is_connected: true,
            },
        }),
    );
    assert!(matches!(
        recv_server_event(&mut host_rx, "join requested 2").await,
        TogetherServerEvent::JoinRequested { .. }
    ));
    host.approve_participant("g2", false).await;
    let decision = relay_recv(&mut relay, "join decision 2").await;
    match decode_message(&decision).unwrap() {
        TogetherMessage::JoinDecision(d) => assert!(!d.approved),
        other => panic!("expected JoinDecision, got {other:?}"),
    }
    let participants = host.current_participants().await;
    assert!(participants.iter().any(|p| p.id == "g2" && p.is_pending));

    host.disconnect().await;
    // Manual disconnect emits Error("Disconnected") (Kotlin finally).
    assert_eq!(
        recv_server_event(&mut host_rx, "disconnected").await,
        TogetherServerEvent::Error {
            message: "Disconnected".to_owned(),
        }
    );
}

#[tokio::test]
async fn online_host_without_token_fails_fast() {
    let (_relay_host, mut host_rx) = {
        let (host, rx) = TogetherOnlineHost::new(
            "s1",
            "k1",
            "host",
            "Alice",
            TogetherRoomSettings::default(),
            None,
            None,
        );
        host.connect("ws://127.0.0.1:9/together").await;
        (host, rx)
    };
    assert_eq!(
        recv_server_event(&mut host_rx, "token missing").await,
        TogetherServerEvent::Error {
            message: "Together token is missing".to_owned(),
        }
    );
}

#[tokio::test]
async fn client_kicked_and_banned_by_fake_relay() {
    use atune_together::messages::{BanParticipant, KickParticipant};

    // Kick with a reason.
    let mut relay = start_fake_relay().await;
    let (client, mut client_rx) = TogetherClient::new(None, None);
    client
        .connect_remote(&format!("ws://{}/together", relay.addr), "s1", "k1", "Bob")
        .await;
    assert!(relay_recv(&mut relay, "hello")
        .await
        .contains("client_hello"));
    relay_send(
        &relay,
        &TogetherMessage::ServerWelcome(ServerWelcome {
            protocol_version: 1,
            session_id: "s1".to_owned(),
            participant_id: "p-self".to_owned(),
            role: ServerRole::Guest,
            is_pending: false,
            settings: TogetherRoomSettings::default(),
        }),
    );
    match recv_client_event(&mut client_rx, "welcome").await {
        TogetherClientEvent::Welcome { welcome } => {
            assert_eq!(welcome.participant_id, "p-self");
        }
        other => panic!("expected Welcome, got {other:?}"),
    }
    relay_send(
        &relay,
        &TogetherMessage::Kick(KickParticipant {
            session_id: "s1".to_owned(),
            participant_id: "p-self".to_owned(),
            reason: Some("nope".to_owned()),
        }),
    );
    match recv_client_event(&mut client_rx, "kick error").await {
        TogetherClientEvent::Error { message } => assert_eq!(message, "nope"),
        other => panic!("expected Error, got {other:?}"),
    }
    assert_eq!(
        recv_client_event(&mut client_rx, "disconnect after kick").await,
        TogetherClientEvent::Disconnected
    );
    client.disconnect().await;

    // Ban without a reason defaults to "Banned".
    let mut relay = start_fake_relay().await;
    let (client, mut client_rx) = TogetherClient::new(None, None);
    client
        .connect_remote(&format!("ws://{}/together", relay.addr), "s1", "k1", "Bob")
        .await;
    assert!(relay_recv(&mut relay, "hello 2")
        .await
        .contains("client_hello"));
    relay_send(
        &relay,
        &TogetherMessage::ServerWelcome(ServerWelcome {
            protocol_version: 1,
            session_id: "s1".to_owned(),
            participant_id: "p-self".to_owned(),
            role: ServerRole::Guest,
            is_pending: false,
            settings: TogetherRoomSettings::default(),
        }),
    );
    assert!(matches!(
        recv_client_event(&mut client_rx, "welcome 2").await,
        TogetherClientEvent::Welcome { .. }
    ));
    relay_send(
        &relay,
        &TogetherMessage::Ban(BanParticipant {
            session_id: "s1".to_owned(),
            participant_id: "p-self".to_owned(),
            reason: None,
        }),
    );
    match recv_client_event(&mut client_rx, "ban error").await {
        TogetherClientEvent::Error { message } => assert_eq!(message, "Banned"),
        other => panic!("expected Error, got {other:?}"),
    }
    client.disconnect().await;
}
