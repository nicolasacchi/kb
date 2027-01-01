//! Golden tests for the kb-term/1 wire contract: every golden JSON file
//! round-trips byte-identically (deserialize then re-serialize), unknown-field
//! strictness is pinned per side, and the binary frame codec is pinned.

use std::path::{Path, PathBuf};

use kb_term::wire::{
    decode_binary, decode_text_frame, encode_binary, encode_envelope, is_valid_sha256_hex,
    is_valid_term_id, parse_s2c_body, s2c_body, ClientFrame, ControlMessage, EnvelopeDecoder,
    ExecData, ExecShell, ExecState, ExistsData, FileData, FsAgentsData, FsChangesData, FsDiffData,
    FsGetData, FsLsData, FsRecentData, FsSide, FsTailData, Harness, MetaData, OutsideCheckData,
    OutsideEndData, Profile, Request, Response, ResumeInfo, SearchData, SearchHit, SearchTerm,
    ServerFrame, SessionHoldersData, SessionInfo, TermMeta, TermSessionEntry, TextFrame, TurnsData,
    UploadData, UploadRemoveData, UsageLimitsData, WireError, MAX_ENVELOPE_LEN,
};

fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("golden")
}

fn read_golden(name: &str) -> Vec<u8> {
    std::fs::read(golden_dir().join(name)).unwrap_or_else(|e| panic!("read golden {name}: {e}"))
}

fn server_goldens() -> Vec<&'static str> {
    vec![
        "sframe_hello.json",
        "sframe_profile.json",
        "sframe_imagedef.json",
        "sframe_seed.json",
        "sframe_resize.json",
        "sframe_sizechanged.json",
        "sframe_gfxreset.json",
        "sframe_exit.json",
        "sframe_clipboard.json",
        "sframe_error.json",
    ]
}

fn client_goldens() -> Vec<&'static str> {
    vec![
        "cframe_resumefrom.json",
        "cframe_takesize.json",
        "cframe_input.json",
        "cframe_ping.json",
    ]
}

fn control_goldens() -> Vec<&'static str> {
    vec![
        "ctrl_viewer_open.json",
        "ctrl_viewer_close.json",
        "ctrl_typed.json",
        "ctrl_stats.json",
    ]
}

fn envelope_goldens() -> Vec<&'static str> {
    vec!["env_ssc_text.hex", "env_ssc_binary.hex", "env_control.hex"]
}

fn request_goldens() -> Vec<&'static str> {
    vec![
        "req_list.json",
        "req_launch.json",
        "req_kill.json",
        "req_resize.json",
        "req_ping.json",
        "req_paste.json",
        "req_enter.json",
        "req_keys.json",
        "req_history.json",
        "req_read.json",
        "req_take_size.json",
        "req_release_size.json",
        "req_grid.json",
        "req_exists.json",
        "req_set_meta.json",
        "req_set_meta_pin.json",
        "req_set_look.json",
        "req_copy.json",
        "req_copy_whole.json",
        "req_swap.json",
        "req_swapped.json",
        "req_make_folder.json",
        "req_place.json",
        "req_changed.json",
        "req_copy_plan.json",
        "req_make_copy.json",
        "req_clone_look.json",
        "req_make_clone.json",
        "req_clones.json",
        "req_clone_act.json",
        "req_clone_act_message.json",
        "req_my_repos.json",
        "req_launch_look.json",
        "req_search.json",
        "req_viewer_open.json",
        "req_viewer_close.json",
        "req_media.json",
        "req_stream.json",
        "req_stream_resume.json",
        "req_stream_history.json",
        "req_stream_profile.json",
        "req_upload.json",
        "req_upload_begin.json",
        "req_upload_append.json",
        "req_upload_commit.json",
        "req_upload_abort.json",
        "req_upload_remove.json",
        "req_fs_ls.json",
        "req_fs_get.json",
        "req_fs_diff.json",
        "req_fs_diff_base.json",
        "req_fs_changes.json",
        "req_fs_changes_copy.json",
        "req_fs_diff_copy.json",
        "req_fs_copies.json",
        "req_fs_recent.json",
        "req_fs_doc.json",
        "req_term_sessions.json",
        "req_session_holders.json",
        "req_outside_check.json",
        "req_outside_end.json",
        "req_usage_limits.json",
        "req_turns.json",
        "req_turn_act.json",
        "req_fs_tail.json",
        "req_fs_tail_window.json",
        "req_fs_tail_agent.json",
        "req_fs_tail_nested.json",
        "req_fs_tail_journal.json",
        "req_fs_tail_run.json",
        "req_fs_agents.json",
        "req_exec.json",
        "req_exec_timeout.json",
        "req_fs_ls_browse.json",
        "req_fs_get_browse.json",
        "req_typed.json",
    ]
}

#[test]
fn server_frames_match_golden() {
    for name in server_goldens() {
        let bytes = read_golden(name);
        let frame: ServerFrame =
            serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("deserialize {name}: {e}"));
        let out = serde_json::to_vec(&frame).unwrap_or_else(|e| panic!("serialize {name}: {e}"));
        assert_eq!(out, bytes, "server frame golden {name}");
    }
}

#[test]
fn client_frames_match_golden() {
    for name in client_goldens() {
        let bytes = read_golden(name);
        let frame: ClientFrame =
            serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("deserialize {name}: {e}"));
        let out = serde_json::to_vec(&frame).unwrap_or_else(|e| panic!("serialize {name}: {e}"));
        assert_eq!(out, bytes, "client frame golden {name}");
    }
}

#[test]
fn client_frame_rejects_unknown_field() {
    let r: Result<ClientFrame, _> = serde_json::from_str(r#"{"t":"ping","extra":1}"#);
    assert!(r.is_err(), "ping with an extra field must be rejected");
}

#[test]
fn server_frame_ignores_unknown_field() {
    let frame: ServerFrame =
        serde_json::from_str(r#"{"t":"seed","offset":1,"len":2,"future":true}"#)
            .expect("server frame must tolerate unknown fields");
    assert_eq!(frame, ServerFrame::Seed { offset: 1, len: 2 });
}

#[test]
fn runner_requests_match_golden() {
    for name in request_goldens() {
        let bytes = read_golden(name);
        let req: Request =
            serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("deserialize {name}: {e}"));
        let out = serde_json::to_vec(&req).unwrap_or_else(|e| panic!("serialize {name}: {e}"));
        assert_eq!(out, bytes, "runner request golden {name}");
    }
}

#[test]
fn rpc_wire_goldens() {
    // The T9 request variants round-trip byte-identically against the
    // committed goldens, and every request rejects unknown fields.
    for name in [
        "req_paste.json",
        "req_enter.json",
        "req_keys.json",
        "req_take_size.json",
        "req_release_size.json",
        "req_grid.json",
        "req_viewer_open.json",
        "req_viewer_close.json",
    ] {
        let bytes = read_golden(name);
        let req: Request =
            serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("deserialize {name}: {e}"));
        let out = serde_json::to_vec(&req).unwrap_or_else(|e| panic!("serialize {name}: {e}"));
        assert_eq!(out, bytes, "runner request golden {name}");
    }
    for bad in [
        r#"{"op":"paste","id":"abcd1234","viewer":"web","text":"x","extra":1}"#,
        r#"{"op":"enter","id":"abcd1234","viewer":"web","blocked":false,"from_composer":true,"extra":1}"#,
        r#"{"op":"keys","id":"abcd1234","viewer":"web","input":{"kind":"named","named":["C-c"]},"extra":1}"#,
        r#"{"op":"keys","id":"abcd1234","viewer":"web","input":{"kind":"named","named":["C-c"],"extra":1}}"#,
        r#"{"op":"take_size","id":"abcd1234","cols":120,"rows":40,"owner":"a","force":false,"extra":1}"#,
        r#"{"op":"viewer_open","id":"abcd1234","viewer":"web","extra":1}"#,
        r#"{"op":"grid","id":"abcd1234","extra":1}"#,
        r#"{"op":"exists","id":"abcd1234","extra":1}"#,
        r#"{"op":"stream","id":"abcd1234","from":null,"profile":"tablet"}"#,
        r#"{"op":"exists"}"#,
        r#"{"op":"set_meta","id":"abcd1234","label":"a","title":"b"}"#,
        r#"{"op":"set_meta","label":"a"}"#,
        r#"{"op":"set_meta","id":"abcd1234","pinned":"yes"}"#,
        r#"{"op":"set_look","id":"abcd1234"}"#,
        r#"{"op":"set_look","id":"abcd1234","look":"sepia"}"#,
        r#"{"op":"set_look","id":"abcd1234","look":"dark","bg":"black"}"#,
        r#"{"op":"copy","sid":"a"}"#,
        r#"{"op":"copy","sid":"a","to_sid":"b","turn":"t-1"}"#,
        r#"{"op":"swap","id":"abcd1234"}"#,
        r#"{"op":"swap","id":"abcd1234","to_sid":"b","enter":true}"#,
        r#"{"op":"swapped","id":"abcd1234"}"#,
        r#"{"op":"make_folder","parent":"/w"}"#,
        r#"{"op":"make_folder","parent":"/w","name":"a","recursive":true}"#,
        r#"{"op":"place"}"#,
        r#"{"op":"changed"}"#,
        r#"{"op":"changed","cwd":"/w","id":"abcd1234"}"#,
        r#"{"op":"place","cwd":"/w","id":"abcd1234"}"#,
        r#"{"op":"copy_plan"}"#,
        r#"{"op":"copy_plan","cwd":"/w","branch":"main"}"#,
        r#"{"op":"make_copy","cwd":"/w"}"#,
        r#"{"op":"make_copy","cwd":"/w","key":"0f2ced58","folder":"/w/x"}"#,
        r#"{"op":"clone_look","address":"a/b"}"#,
        r#"{"op":"clone_look","address":"a/b","parent":"/w","url":"a/b"}"#,
        r#"{"op":"make_clone","key":"0f2ced58","address":"a/b","parent":"/w","name":"b"}"#,
        r#"{"op":"make_clone","key":"0f2ced58","address":"a/b","parent":"/w","name":"b","harness":"claude","launch":"{}","command":"x"}"#,
        r#"{"op":"clones","all":true}"#,
        r#"{"op":"clone_act","key":"0f2ced58"}"#,
        r#"{"op":"clone_act","key":"0f2ced58","act":{"do":"stop","folder":"/w"}}"#,
        r#"{"op":"clone_act","key":"0f2ced58","act":{"do":"remove"}}"#,
        r#"{"op":"my_repos","token":true}"#,
        r#"{"op":"search","text":"ab","regex":true}"#,
        r#"{"op":"search"}"#,
    ] {
        let r: Result<Request, _> = serde_json::from_str(bad);
        assert!(r.is_err(), "unknown field must be rejected: {bad}");
    }
}

#[test]
fn runner_request_rejects_unknown_op() {
    let r: Result<Request, _> = serde_json::from_str(r#"{"op":"bogus"}"#);
    assert!(r.is_err(), "unknown op must be rejected");
}

#[test]
fn runner_request_rejects_unknown_field() {
    let r: Result<Request, _> = serde_json::from_str(r#"{"op":"list","x":1}"#);
    assert!(r.is_err(), "list with an extra field must be rejected");
}

#[test]
fn runner_response_and_session_info_match_golden() {
    for name in ["resp_ok.json", "resp_err.json"] {
        let bytes = read_golden(name);
        let resp: Response =
            serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("deserialize {name}: {e}"));
        let out = serde_json::to_vec(&resp).unwrap_or_else(|e| panic!("serialize {name}: {e}"));
        assert_eq!(out, bytes, "runner response golden {name}");
    }
    let bytes = read_golden("session_info.json");
    let info: SessionInfo = serde_json::from_slice(&bytes).expect("deserialize session_info.json");
    let out = serde_json::to_vec(&info).expect("serialize session_info.json");
    assert_eq!(out, bytes, "session_info golden");
}

#[test]
fn runner_response_list_payload_is_session_info_array() {
    // `List` is the one response whose `data` is a typed array: pin that the
    // golden parses as `Response::Ok` whose payload deserializes into
    // `Vec<SessionInfo>` and re-serializes to the `session_info.json` golden
    // (spec: SessionInfo is "what List returns inside data, as an array").
    let bytes = read_golden("resp_list.json");
    let resp: Response = serde_json::from_slice(&bytes)
        .unwrap_or_else(|e| panic!("deserialize resp_list.json: {e}"));
    let out = serde_json::to_vec(&resp).unwrap_or_else(|e| panic!("serialize resp_list.json: {e}"));
    assert_eq!(out, bytes, "runner response golden resp_list.json");
    match resp {
        Response::Ok { data } => {
            let infos: Vec<SessionInfo> = serde_json::from_value(data)
                .expect("list payload must deserialize as a SessionInfo array");
            assert_eq!(infos.len(), 1);
            let back = serde_json::to_vec(&infos[0]).expect("serialize SessionInfo element");
            assert_eq!(
                back,
                read_golden("session_info.json"),
                "each list element must match the session_info golden"
            );
        }
        Response::Err { .. } => panic!("resp_list.json must be an Ok response"),
    }
}

#[test]
fn binary_frame_roundtrip() {
    // 0x0002030405060708 < 2^53, so the decode bound does not fire.
    let enc = encode_binary(0x0002030405060708, b"hi");
    assert_eq!(enc, vec![0, 2, 3, 4, 5, 6, 7, 8, b'h', b'i']);
    let (off, payload) = decode_binary(&enc).expect("decode must succeed");
    assert_eq!(off, 0x0002030405060708);
    assert_eq!(payload, b"hi");
    let empty = encode_binary(7, b"");
    let (off, payload) = decode_binary(&empty).expect("empty payload must decode");
    assert_eq!(off, 7);
    assert!(payload.is_empty());
    assert_eq!(
        decode_binary(&[1, 2, 3, 4, 5, 6, 7]),
        Err(WireError::ShortBinaryFrame)
    );
}

#[test]
fn decode_binary_rejects_offset_at_2pow53() {
    let mut frame = (1u64 << 53).to_be_bytes().to_vec();
    assert_eq!(decode_binary(&frame), Err(WireError::OffsetOutOfRange));
    frame.extend_from_slice(b"x");
    assert_eq!(decode_binary(&frame), Err(WireError::OffsetOutOfRange));
    // 2^53 - 1 is the largest legal offset.
    let ok = ((1u64 << 53) - 1).to_be_bytes();
    let (off, payload) = decode_binary(&ok).expect("2^53 - 1 must decode");
    assert_eq!(off, (1u64 << 53) - 1);
    assert!(payload.is_empty());
}

#[test]
fn control_messages_match_golden() {
    for name in control_goldens() {
        let bytes = read_golden(name);
        let msg: ControlMessage =
            serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("deserialize {name}: {e}"));
        let out = serde_json::to_vec(&msg).unwrap_or_else(|e| panic!("serialize {name}: {e}"));
        assert_eq!(out, bytes, "control message golden {name}");
    }
}

#[test]
fn envelope_goldens_match() {
    for name in envelope_goldens() {
        let raw = read_golden(name);
        let hex = std::str::from_utf8(&raw)
            .expect("envelope golden must be utf8 hex")
            .trim();
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).expect("hex pair"))
            .collect();
        let mut dec = EnvelopeDecoder::new();
        let envs = dec.push(&bytes).expect("envelope golden must decode");
        assert_eq!(envs.len(), 1, "envelope golden {name} is one frame");
        let re = encode_envelope(envs[0].kind, &envs[0].body).expect("re-encode");
        assert_eq!(re, bytes, "envelope golden {name} round-trips");
    }
}

#[test]
fn envelope_codec_roundtrip_and_split_streaming() {
    let body = s2c_body("v1", b"{\"t\":\"ping\"}").expect("s2c body");
    let (id, frame) = parse_s2c_body(&body).expect("parse s2c body");
    assert_eq!(id, "v1");
    assert_eq!(frame, b"{\"t\":\"ping\"}");
    let mut buf = encode_envelope(0, &body).expect("encode");
    buf.extend_from_slice(&encode_envelope(2, b"{\"t\":\"stats\"}").expect("encode"));
    let mut dec = EnvelopeDecoder::new();
    assert!(dec.push(&buf[..3]).expect("partial prefix").is_empty());
    let rest = dec.push(&buf[3..]).expect("rest");
    assert_eq!(rest.len(), 2);
    assert_eq!(rest[0].kind, 0);
    assert_eq!(rest[1].kind, 2);
    assert_eq!(rest[1].body, b"{\"t\":\"stats\"}");
}

#[test]
fn envelope_negatives() {
    assert_eq!(encode_envelope(9, b"x"), Err(WireError::BadEnvelope));
    assert_eq!(
        s2c_body(&"a".to_string().repeat(300), b""),
        Err(WireError::BadEnvelope)
    );
    assert_eq!(parse_s2c_body(&[]), Err(WireError::BadEnvelope));
    assert_eq!(parse_s2c_body(&[5, b'a']), Err(WireError::BadEnvelope));
    let mut dec = EnvelopeDecoder::new();
    assert_eq!(dec.push(&[0, 0, 0, 0, 0]), Err(WireError::BadEnvelope));
    let mut dec2 = EnvelopeDecoder::new();
    assert_eq!(dec2.push(&[0, 0, 0, 2, 9, 65]), Err(WireError::BadEnvelope));
}

#[test]
fn decode_text_frame_handles_unknown_and_malformed() {
    let raw = r#"{"t":"future-kind","x":[1,2,3]}"#;
    match decode_text_frame(raw).expect("unknown must decode") {
        TextFrame::Unknown(s) => assert_eq!(s, raw),
        other => panic!("unknown t must be Unknown, got {other:?}"),
    }
    assert_eq!(decode_text_frame("{"), Err(WireError::MalformedJson));
    assert_eq!(decode_text_frame("not json"), Err(WireError::MalformedJson));
    assert_eq!(decode_text_frame("[1,2,3]"), Err(WireError::MalformedJson));
    assert_eq!(
        decode_text_frame(r#"{"x":1}"#),
        Err(WireError::MalformedJson)
    );
    // Known variants route to their enums.
    match decode_text_frame(r#"{"t":"ping"}"#).expect("ping") {
        TextFrame::Client(ClientFrame::Ping {}) => {}
        other => panic!("ping must be ClientFrame::Ping, got {other:?}"),
    }
    let open = serde_json::to_value(ControlMessage::ViewerOpen {
        viewer: "v1".to_string(),
        profile: Profile::Desktop,
        resume: Some(ResumeInfo {
            offset: 5,
            mseq: 2,
            epoch: "ab".to_string(),
        }),
        history: Some(2000),
    })
    .expect("to value");
    match decode_text_frame(&serde_json::to_string(&open).expect("to string")).expect("open") {
        TextFrame::Control(ControlMessage::ViewerOpen {
            viewer,
            resume,
            history,
            ..
        }) => {
            assert_eq!(viewer, "v1");
            assert_eq!(resume.unwrap().offset, 5);
            assert_eq!(history, Some(2000));
        }
        other => panic!("open must route, got {other:?}"),
    }
}

#[test]
fn harness_set_is_closed_and_ordered() {
    let names: Vec<&str> = Harness::ALL.iter().map(|h| h.as_str()).collect();
    assert_eq!(names, vec!["claude", "codex", "opencode", "grok", "omp"]);
    let r: Result<Harness, _> = serde_json::from_str(r#""glee""#);
    assert!(
        r.is_err(),
        "an unknown harness name must fail to deserialize"
    );
    // kimi support was removed: it is no longer a wire harness.
    let k: Result<Harness, _> = serde_json::from_str(r#""kimi""#);
    assert!(k.is_err(), "kimi must fail to deserialize");
}

#[test]
fn term_id_charset() {
    assert!(is_valid_term_id("abcd1234"));
    assert!(is_valid_term_id("abcd1234abcd"));
    assert!(!is_valid_term_id("abcd123"));
    assert!(!is_valid_term_id("abcd1234abcd1"));
    assert!(!is_valid_term_id("ABCD1234"));
    assert!(!is_valid_term_id("abcd-123"));
    assert!(!is_valid_term_id("abcd.123"));
    assert!(!is_valid_term_id("abcd/123"));
    assert!(!is_valid_term_id(""));
}

#[test]
fn sha256_hex_charset() {
    // The sha256 of the empty string (the Media golden key) is 64 lowercase
    // hex characters.
    assert!(is_valid_sha256_hex(
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    ));
    assert!(!is_valid_sha256_hex(
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b85"
    ));
    assert!(!is_valid_sha256_hex(
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b8550"
    ));
    assert!(!is_valid_sha256_hex(
        "E3B0C44298FC1C149AFBF4C8996FB92427AE41E4649B934CA495991B7852B855"
    ));
    assert!(!is_valid_sha256_hex(
        "g3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    ));
    assert!(!is_valid_sha256_hex(""));
}

#[test]
fn golden_files_are_complete() {
    let mut expected: Vec<String> = server_goldens()
        .into_iter()
        .chain(client_goldens())
        .chain(control_goldens())
        .chain(envelope_goldens())
        .chain(request_goldens())
        .chain([
            "resp_ok.json",
            "resp_err.json",
            "resp_list.json",
            "session_info.json",
            "session_info_meta.json",
            "session_info_look.json",
            "look_data.json",
            "way_copy_data.json",
            "folder_data.json",
            "place_data.json",
            "place_data_no_git.json",
            "changed_data.json",
            "copy_plan_data.json",
            "copy_plan_data_not_a_repo.json",
            "own_copy_data.json",
            "own_copy_data_failed.json",
            "clone_look_data.json",
            "clone_look_data_password.json",
            "clones_data.json",
            "clone_act_data.json",
            "my_repos_data.json",
            "meta_data.json",
            "upload_data.json",
            "file_data.json",
            "upload_remove_data.json",
            "fs_ls_data.json",
            "fs_get_data.json",
            "fs_diff_data.json",
            "fs_changes_data.json",
            "fs_changes_data_place.json",
            "fs_changes_data_own_copy.json",
            "fs_copies_data.json",
            "fs_recent_data.json",
            "term_sessions_data.json",
            "session_holders_data.json",
            "outside_check_data.json",
            "outside_end_data.json",
            "usage_limits_data.json",
            "turns_data.json",
            "fs_tail_data.json",
            "fs_agents_data.json",
            "exec_data.json",
            "exec_data_timed_out.json",
            "exists_data.json",
            "search_data.json",
        ])
        .map(str::to_string)
        .collect();
    expected.sort();
    let mut actual: Vec<String> = std::fs::read_dir(golden_dir())
        .unwrap_or_else(|e| panic!("list golden dir: {e}"))
        .map(|e| {
            e.unwrap_or_else(|e| panic!("golden dir entry: {e}"))
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    actual.sort();
    assert_eq!(
        actual, expected,
        "golden directory must match the pinned set"
    );
}

#[test]
fn envelope_length_capped_at_max_envelope_len() {
    // Boundary: a body of MAX_ENVELOPE_LEN - 1 bytes (length == the cap) is fine.
    let ok = vec![0u8; MAX_ENVELOPE_LEN - 1];
    let env = encode_envelope(0, &ok).expect("boundary envelope must encode");
    assert_eq!(env.len(), 4 + MAX_ENVELOPE_LEN);
    // One byte more fails the encoder.
    let too_big = vec![0u8; MAX_ENVELOPE_LEN];
    assert_eq!(encode_envelope(0, &too_big), Err(WireError::BadEnvelope));
    // A decoder fed only a header claiming MAX+1 fails immediately,
    // without waiting for the body.
    let mut dec = EnvelopeDecoder::new();
    let hdr = (MAX_ENVELOPE_LEN as u32 + 1).to_be_bytes();
    assert_eq!(dec.push(&hdr), Err(WireError::BadEnvelope));
    // The boundary envelope split across pushes still decodes.
    let mut dec2 = EnvelopeDecoder::new();
    assert!(dec2.push(&env[..10]).expect("partial").is_empty());
    let done = dec2.push(&env[10..]).expect("rest");
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].body.len(), MAX_ENVELOPE_LEN - 1);
}

#[test]
fn decode_text_frame_rejects_missing_required_fields() {
    // Lock-step with the TS decoder: a known `t` must carry every
    // required field and a partial nested ResumeInfo is rejected too.
    // These cover every ServerFrame field that once carried a serde
    // default (seq, offset, profile.image) plus a partial nested resume.
    let cases = [
        r#"{"t":"seed","offset":1000}"#,
        r#"{"t":"hello","proto":"kb-term/1","session":"s"}"#,
        r#"{"t":"resumefrom","offset":1000,"epoch":"e"}"#,
        r#"{"t":"imagedef","id":1,"gen":1,"sha256":"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855","mime":"image/png","w":1,"h":1,"cols":1,"rows":1,"offset":1}"#,
        r#"{"t":"imagedef","seq":1,"id":1,"gen":1,"sha256":"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855","mime":"image/png","w":1,"h":1,"cols":1,"rows":1}"#,
        r#"{"t":"resize","cols":80,"rows":24}"#,
        r#"{"t":"resize","seq":1,"cols":80,"rows":24}"#,
        r#"{"t":"sizechanged","seq":1,"cols":80,"rows":24,"by":"v1"}"#,
        r#"{"t":"gfxreset","gen":1,"offset":1}"#,
        r#"{"t":"exit","code":0,"offset":1}"#,
        r#"{"t":"exit","seq":1,"code":0}"#,
        r#"{"t":"clipboard","data_b64":""}"#,
        r#"{"t":"profile","xterm":"6.0.0","serialize":"0.14.0","width":"unicode-graphemes@0.4.0","cols":120,"rows":40,"scrollback":50000,"scroll_on_erase_in_display":true,"cell_px_w":9,"cell_px_h":18,"theme":null}"#,
        r#"{"t":"viewer-open","viewer":"v1","profile":"desktop","resume":{}}"#,
        r#"{"t":"viewer-open","viewer":"v1","profile":"desktop","resume":{"offset":1}}"#,
    ];
    for raw in cases {
        assert_eq!(
            decode_text_frame(raw),
            Err(WireError::MalformedJson),
            "missing required field must be rejected: {raw}"
        );
    }
}

#[test]
fn decode_text_frame_rejects_offsets_at_2pow53() {
    // Lock-step with the TS `reqUint` cap (Number.MAX_SAFE_INTEGER): text
    // u64 offsets/seqs at or above 2^53 are OffsetOutOfRange on both sides.
    // 2^53 - 1 is the largest legal value and still decodes.
    assert!(
        decode_text_frame(r#"{"t":"seed","offset":9007199254740991,"len":1}"#).is_ok(),
        "2^53 - 1 must decode"
    );
    assert_eq!(
        decode_text_frame(r#"{"t":"seed","offset":9007199254740992,"len":1}"#),
        Err(WireError::OffsetOutOfRange)
    );
    assert_eq!(
        decode_text_frame(r#"{"t":"seed","offset":0,"len":9007199254740992}"#),
        Err(WireError::OffsetOutOfRange)
    );
    assert_eq!(
        decode_text_frame(r#"{"t":"resumefrom","offset":0,"mseq":9007199254740992,"epoch":"e"}"#),
        Err(WireError::OffsetOutOfRange)
    );
    assert_eq!(
        decode_text_frame(
            r#"{"t":"viewer-open","viewer":"v1","profile":"desktop","resume":{"offset":9007199254740992,"mseq":0,"epoch":"e"}}"#
        ),
        Err(WireError::OffsetOutOfRange)
    );
    assert_eq!(
        decode_text_frame(r#"{"t":"clipboard","offset":9007199254740992,"data_b64":""}"#),
        Err(WireError::OffsetOutOfRange)
    );
}

#[test]
fn upload_data_matches_golden() {
    let bytes = read_golden("upload_data.json");
    let data: UploadData = serde_json::from_slice(&bytes).expect("deserialize upload_data.json");
    let out = serde_json::to_vec(&data).expect("serialize upload_data.json");
    assert_eq!(out, bytes, "upload_data golden");
}

#[test]
fn file_data_matches_golden() {
    let bytes = read_golden("file_data.json");
    let data: FileData = serde_json::from_slice(&bytes).expect("deserialize file_data.json");
    let out = serde_json::to_vec(&data).expect("serialize file_data.json");
    assert_eq!(out, bytes, "file_data golden");
}

#[test]
fn upload_remove_data_matches_golden() {
    let bytes = read_golden("upload_remove_data.json");
    let data: UploadRemoveData =
        serde_json::from_slice(&bytes).expect("deserialize upload_remove_data.json");
    let out = serde_json::to_vec(&data).expect("serialize upload_remove_data.json");
    assert_eq!(out, bytes, "upload_remove_data golden");
}

#[test]
fn fs_ls_data_matches_golden() {
    let bytes = read_golden("fs_ls_data.json");
    let data: FsLsData = serde_json::from_slice(&bytes).expect("deserialize fs_ls_data.json");
    let out = serde_json::to_vec(&data).expect("serialize fs_ls_data.json");
    assert_eq!(out, bytes, "fs_ls_data golden");
}

#[test]
fn fs_get_data_matches_golden() {
    let bytes = read_golden("fs_get_data.json");
    let data: FsGetData = serde_json::from_slice(&bytes).expect("deserialize fs_get_data.json");
    let out = serde_json::to_vec(&data).expect("serialize fs_get_data.json");
    assert_eq!(out, bytes, "fs_get_data golden");
}

#[test]
fn fs_diff_data_matches_golden() {
    let bytes = read_golden("fs_diff_data.json");
    let data: FsDiffData = serde_json::from_slice(&bytes).expect("deserialize fs_diff_data.json");
    let out = serde_json::to_vec(&data).expect("serialize fs_diff_data.json");
    assert_eq!(out, bytes, "fs_diff_data golden");
}

#[test]
fn fs_diff_request_rejects_unknown_and_missing_fields() {
    for bad in [
        r#"{"op":"fs_diff","id":"abcd1234","path":"a","extra":1}"#,
        r#"{"op":"fs_diff","id":"abcd1234"}"#,
        r#"{"op":"fs_diff","id":"abcd1234","path":"a","root":"cwd"}"#,
    ] {
        let r: Result<Request, _> = serde_json::from_str(bad);
        assert!(r.is_err(), "must be rejected: {bad}");
    }
}

#[test]
fn fs_requests_reject_unknown_fields() {
    for bad in [
        r#"{"op":"fs_ls","id":"abcd1234","root":"cwd","path":"","extra":1}"#,
        r#"{"op":"fs_get","id":"abcd1234","root":"cwd","path":"a","offset":0,"len":1,"extra":1}"#,
        // A missing field is refused too: no silent default for a root or an offset.
        r#"{"op":"fs_ls","id":"abcd1234","path":""}"#,
        r#"{"op":"fs_get","id":"abcd1234","root":"cwd","path":"a","len":1}"#,
    ] {
        let r: Result<Request, _> = serde_json::from_str(bad);
        assert!(r.is_err(), "must be rejected: {bad}");
    }
}

#[test]
fn chunked_upload_requests_reject_unknown_fields() {
    for bad in [
        r#"{"op":"upload_begin","id":"abcd1234","name":"a","mime":"x/y","size":1,"extra":1}"#,
        r#"{"op":"upload_append","id":"abcd1234","upload":"0123456789abcdef0123456789abcdef","offset":0,"len":1,"extra":1}"#,
        r#"{"op":"upload_commit","id":"abcd1234","upload":"0123456789abcdef0123456789abcdef","extra":1}"#,
        r#"{"op":"upload_abort","id":"abcd1234","upload":"0123456789abcdef0123456789abcdef","extra":1}"#,
        r#"{"op":"upload_remove","id":"abcd1234","name":"0123456789ab-a.md","extra":1}"#,
        r#"{"op":"upload_remove","id":"abcd1234"}"#,
    ] {
        let r: Result<Request, _> = serde_json::from_str(bad);
        assert!(r.is_err(), "unknown field must be rejected: {bad}");
    }
}

#[test]
fn upload_and_typed_requests_reject_unknown_fields() {
    for bad in [
        r#"{"op":"upload","id":"abcd1234","mime":"image/png","len":1,"name":"x.png"}"#,
        r#"{"op":"typed","id":"abcd1234","viewer":"ws-abcd1234","extra":1}"#,
    ] {
        let r: Result<Request, _> = serde_json::from_str(bad);
        assert!(r.is_err(), "unknown field must be rejected: {bad}");
    }
}

#[test]
fn hello_viewer_is_optional_and_omitted_when_absent() {
    // The older golden (no viewer) still parses, and re-serializes without
    // inventing a `viewer` key.
    let old = r#"{"t":"hello","proto":"kb-term/1","session":"abcd1234","epoch":"00000001","harness":"omp","bound_sid":null}"#;
    let frame: ServerFrame = serde_json::from_str(old).expect("hello without viewer");
    assert_eq!(serde_json::to_string(&frame).unwrap(), old);
    // With a viewer the key rides last and round-trips.
    let new = r#"{"t":"hello","proto":"kb-term/1","session":"abcd1234","epoch":"00000001","harness":"omp","bound_sid":null,"viewer":"ws-abcd1234"}"#;
    let frame: ServerFrame = serde_json::from_str(new).expect("hello with viewer");
    assert_eq!(serde_json::to_string(&frame).unwrap(), new);
}

/// The ONE epoch grammar: the golden table at
/// `tests/fixtures/epoch-grammar.json` also drives kb-server's
/// `parse_resume` and the tap's `validEpoch`.
#[test]
fn epoch_validator_matches_the_shared_golden_table() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/epoch-grammar.json");
    let table: serde_json::Value =
        serde_json::from_slice(&std::fs::read(path).expect("epoch-grammar.json")).unwrap();
    let list = |k: &str| -> Vec<String> {
        table[k]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect()
    };
    // The runner's bare-resume marker (`""`) is the tap's alone: a
    // client-supplied epoch is never empty.
    let (accept, mut reject) = (list("accept"), list("reject"));
    reject.extend(list("runner_sentinel"));
    assert!(
        accept.len() >= 8 && reject.len() >= 8,
        "table not truncated"
    );
    for e in &accept {
        assert!(kb_term::wire::is_valid_epoch(e), "accepts {e:?}");
    }
    for e in &reject {
        assert!(!kb_term::wire::is_valid_epoch(e), "rejects {e:?}");
    }
}

#[test]
fn usage_limits_data_matches_golden() {
    let bytes = read_golden("usage_limits_data.json");
    let data: UsageLimitsData =
        serde_json::from_slice(&bytes).expect("deserialize usage_limits_data.json");
    let out = serde_json::to_vec(&data).expect("serialize usage_limits_data.json");
    assert_eq!(out, bytes, "usage_limits_data golden");
}

#[test]
fn turns_data_matches_golden_and_an_act_is_one_of_two_words() {
    let bytes = read_golden("turns_data.json");
    let data: TurnsData = serde_json::from_slice(&bytes).expect("deserialize turns_data.json");
    let out = serde_json::to_vec(&data).expect("serialize turns_data.json");
    assert_eq!(out, bytes, "turns_data golden");
    for bad in [
        r#"{"op":"turn_act","id":"abcd1234","act":"last"}"#,
        r#"{"op":"turn_act","id":"abcd1234"}"#,
        r#"{"op":"turn_act","act":"stop"}"#,
        r#"{"op":"turns","all":true}"#,
    ] {
        let r: Result<Request, _> = serde_json::from_str(bad);
        assert!(r.is_err(), "must be rejected: {bad}");
    }
}

#[test]
fn fs_changes_data_matches_golden() {
    let bytes = read_golden("fs_changes_data.json");
    let data: FsChangesData =
        serde_json::from_slice(&bytes).expect("deserialize fs_changes_data.json");
    let out = serde_json::to_vec(&data).expect("serialize fs_changes_data.json");
    assert_eq!(out, bytes, "fs_changes_data golden");
}

#[test]
fn fs_copies_goldens_match() {
    use kb_term::wire::FsCopiesData;
    let bytes = read_golden("fs_copies_data.json");
    let data: FsCopiesData = serde_json::from_slice(&bytes).expect("fs_copies_data.json");
    assert_eq!(serde_json::to_vec(&data).unwrap(), bytes);
    let bytes = read_golden("fs_changes_data_place.json");
    let data: FsChangesData = serde_json::from_slice(&bytes).expect("fs_changes_data_place.json");
    assert_eq!(serde_json::to_vec(&data).unwrap(), bytes);
    for bad in [
        r#"{"op":"fs_copies"}"#,
        r#"{"op":"fs_copies","id":"abcd1234","folder":"/w"}"#,
        r#"{"op":"fs_changes","id":"abcd1234","base":"head","folder":"/w"}"#,
    ] {
        let r: Result<Request, _> = serde_json::from_str(bad);
        assert!(r.is_err(), "must be rejected: {bad}");
    }
}

#[test]
fn a_base_is_one_of_two_words_and_optional_only_for_a_diff() {
    for bad in [
        r#"{"op":"fs_changes","id":"abcd1234"}"#,
        r#"{"op":"fs_changes","id":"abcd1234","base":"HEAD~3"}"#,
        r#"{"op":"fs_changes","id":"abcd1234","base":"head","path":"a"}"#,
        r#"{"op":"fs_diff","id":"abcd1234","path":"a","base":"main"}"#,
    ] {
        let r: Result<Request, _> = serde_json::from_str(bad);
        assert!(r.is_err(), "must be rejected: {bad}");
    }
}

#[test]
fn fs_recent_data_matches_golden() {
    let bytes = read_golden("fs_recent_data.json");
    let data: FsRecentData =
        serde_json::from_slice(&bytes).expect("deserialize fs_recent_data.json");
    let out = serde_json::to_vec(&data).expect("serialize fs_recent_data.json");
    assert_eq!(out, bytes, "fs_recent_data golden");
}

#[test]
fn fs_recent_request_rejects_unknown_and_missing_fields() {
    for bad in [
        r#"{"op":"fs_recent","id":"abcd1234","extra":1}"#,
        r#"{"op":"fs_recent","id":"abcd1234","root":"cwd"}"#,
        r#"{"op":"fs_recent","id":"abcd1234","path":"a"}"#,
        r#"{"op":"fs_recent"}"#,
    ] {
        let r: Result<Request, _> = serde_json::from_str(bad);
        assert!(r.is_err(), "must be rejected: {bad}");
    }
}

#[test]
fn fs_tail_data_matches_golden() {
    let bytes = read_golden("fs_tail_data.json");
    let data: FsTailData = serde_json::from_slice(&bytes).expect("deserialize fs_tail_data.json");
    let out = serde_json::to_vec(&data).expect("serialize fs_tail_data.json");
    assert_eq!(out, bytes, "fs_tail_data golden");
    assert_eq!(data.lines, "{\"n\":1}\n");
}

/// A pre-fragment-guard runner omits `fragment_dropped`; the reader defaults it.
#[test]
fn fs_tail_data_tolerates_a_missing_fragment_flag() {
    let d: FsTailData = serde_json::from_str(
        r#"{"inode":1,"size":2,"start_offset":0,"next_offset":2,"truncated_restart":false,"lines":""}"#,
    )
    .expect("older shape");
    assert!(!d.fragment_dropped);
}

#[test]
fn fs_tail_request_shape_is_closed() {
    // `from`, `inode` and `max_bytes` are optional; the rest are required.
    for ok in [
        r#"{"op":"fs_tail","harness":"claude","session_id":"s1","cwd":""}"#,
        r#"{"op":"fs_tail","harness":"claude","session_id":"s1","cwd":"/w","from":0,"inode":1,"max_bytes":2}"#,
    ] {
        let r: Result<Request, _> = serde_json::from_str(ok);
        assert!(r.is_ok(), "must parse: {ok}");
    }
    for bad in [
        r#"{"op":"fs_tail","harness":"claude","session_id":"s1","cwd":"/w","extra":1}"#,
        r#"{"op":"fs_tail","harness":"claude","cwd":"/w"}"#,
        r#"{"op":"fs_tail","session_id":"s1","cwd":"/w"}"#,
        r#"{"op":"fs_tail","harness":"nope","session_id":"s1","cwd":"/w"}"#,
        r#"{"op":"fs_tail","harness":"claude","session_id":"s1","cwd":"/w","from":-1}"#,
        r#"{"op":"fs_tail"}"#,
    ] {
        let r: Result<Request, _> = serde_json::from_str(bad);
        assert!(r.is_err(), "must be rejected: {bad}");
    }
}

#[test]
fn fs_agents_data_matches_golden() {
    let bytes = read_golden("fs_agents_data.json");
    let data: FsAgentsData =
        serde_json::from_slice(&bytes).expect("deserialize fs_agents_data.json");
    let out = serde_json::to_vec(&data).expect("serialize fs_agents_data.json");
    assert_eq!(out, bytes, "fs_agents_data golden");
}

#[test]
fn a_side_file_is_named_by_closed_shapes_and_absent_for_the_transcript() {
    let plain: Request =
        serde_json::from_slice(&read_golden("req_fs_tail.json")).expect("req_fs_tail");
    assert!(matches!(plain, Request::FsTail { side: None, .. }));
    let agent: Request =
        serde_json::from_slice(&read_golden("req_fs_tail_agent.json")).expect("req_fs_tail_agent");
    let Request::FsTail { side, .. } = agent else {
        panic!("expected fs_tail");
    };
    assert_eq!(
        side,
        Some(FsSide::Agent {
            run: Some("wf_00000001-aaa".to_string()),
            parent: None,
            id: "a00000000000000b1".to_string(),
        })
    );
    for bad in [
        r#"{}"#,
        r#"{"kind":"agent"}"#,
        r#"{"kind":"journal"}"#,
        r#"{"kind":"run"}"#,
        r#"{"kind":"run","run":"r1","id":"a1"}"#,
        r#"{"kind":"script","run":"r1"}"#,
        r#"{"kind":"agent","id":"a1","path":"/x"}"#,
    ] {
        let line = format!(
            r#"{{"op":"fs_tail","harness":"claude","session_id":"s1","cwd":"/w","side":{bad}}}"#
        );
        assert!(
            serde_json::from_str::<Request>(&line).is_err(),
            "must be rejected: {bad}"
        );
    }
}

#[test]
fn exec_request_goldens_carry_the_contract_fields() {
    let bare: Request = serde_json::from_slice(&read_golden("req_exec.json")).expect("req_exec");
    assert_eq!(
        bare,
        Request::Exec {
            id: "abcd1234".to_string(),
            command: "ls -la".to_string(),
            shell: ExecShell::Sh,
            timeout_secs: None,
        }
    );
    // An absent timeout is omitted on the wire, never written as null.
    assert!(!String::from_utf8(read_golden("req_exec.json"))
        .unwrap()
        .contains("timeout_secs"));
    let timed: Request =
        serde_json::from_slice(&read_golden("req_exec_timeout.json")).expect("req_exec_timeout");
    assert_eq!(
        timed,
        Request::Exec {
            id: "abcd1234".to_string(),
            command: "make test".to_string(),
            shell: ExecShell::Bash,
            timeout_secs: Some(60),
        }
    );
}

#[test]
fn exec_request_rejects_unknown_and_missing_fields() {
    for bad in [
        r#"{"op":"exec","id":"abcd1234","command":"ls","shell":"sh","extra":1}"#,
        r#"{"op":"exec","id":"abcd1234","command":"ls","shell":"sh","cwd":"/w"}"#,
        r#"{"op":"exec","id":"abcd1234","command":"ls"}"#,
        r#"{"op":"exec","id":"abcd1234","shell":"sh"}"#,
        r#"{"op":"exec","id":"abcd1234","command":"ls","shell":"fish"}"#,
        r#"{"op":"exec"}"#,
    ] {
        let r: Result<Request, _> = serde_json::from_str(bad);
        assert!(r.is_err(), "must be rejected: {bad}");
    }
}

#[test]
fn exec_data_matches_golden() {
    for name in ["exec_data.json", "exec_data_timed_out.json"] {
        let bytes = read_golden(name);
        let data: ExecData =
            serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("deserialize {name}: {e}"));
        let out = serde_json::to_vec(&data).unwrap_or_else(|e| panic!("serialize {name}: {e}"));
        assert_eq!(out, bytes, "exec data golden {name}");
    }
    // Every field is always present: an absent exit code or signal is null.
    let timed_out: ExecData =
        serde_json::from_slice(&read_golden("exec_data_timed_out.json")).unwrap();
    assert_eq!(timed_out.state, ExecState::TimedOut);
    assert_eq!((timed_out.exit_code, timed_out.signal), (None, Some(15)));
    let text = String::from_utf8(read_golden("exec_data_timed_out.json")).unwrap();
    assert!(text.contains(r#""exit_code":null"#), "{text}");
}

#[test]
fn term_sessions_data_matches_golden() {
    let bytes = read_golden("term_sessions_data.json");
    let data: Vec<TermSessionEntry> =
        serde_json::from_slice(&bytes).expect("deserialize term_sessions_data.json");
    let out = serde_json::to_vec(&data).expect("serialize term_sessions_data.json");
    assert_eq!(out, bytes, "term_sessions_data golden");
}

#[test]
fn term_sessions_request_rejects_unknown_fields() {
    for bad in [
        r#"{"op":"term_sessions","id":"abcd1234"}"#,
        r#"{"op":"term_sessions","extra":1}"#,
    ] {
        let r: Result<Request, _> = serde_json::from_str(bad);
        assert!(r.is_err(), "must be rejected: {bad}");
    }
}

#[test]
fn session_holders_data_matches_golden() {
    let bytes = read_golden("session_holders_data.json");
    let data: SessionHoldersData =
        serde_json::from_slice(&bytes).expect("deserialize session_holders_data.json");
    let out = serde_json::to_vec(&data).expect("serialize session_holders_data.json");
    assert_eq!(out, bytes, "session_holders_data golden");
}

#[test]
fn session_holders_request_rejects_unknown_fields() {
    for bad in [
        r#"{"op":"session_holders","pid":4242}"#,
        r#"{"op":"session_holders","session_id":"s1"}"#,
    ] {
        let r: Result<Request, _> = serde_json::from_str(bad);
        assert!(r.is_err(), "must be rejected: {bad}");
    }
}

#[test]
fn the_answers_about_a_program_outside_match_their_goldens() {
    let bytes = read_golden("outside_check_data.json");
    let data: OutsideCheckData = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(serde_json::to_vec(&data).unwrap(), bytes);
    let bytes = read_golden("outside_end_data.json");
    let data: OutsideEndData = serde_json::from_slice(&bytes).unwrap();
    assert!(!data.gone);
    assert_eq!(serde_json::to_vec(&data).unwrap(), bytes);
}

/// The caller names a session. A pid, a folder or a way to insist is refused.
#[test]
fn a_request_about_a_program_outside_rejects_unknown_fields() {
    for op in ["outside_check", "outside_end"] {
        for extra in [r#""pid":4242"#, r#""cwd":"/w""#, r#""force":true"#] {
            let seen = if op == "outside_end" {
                r#","seen":"m""#
            } else {
                ""
            };
            let ask = |more: &str| {
                format!(r#"{{"op":"{op}","harness":"omp","session_id":"s1"{seen}{more}}}"#)
            };
            assert!(serde_json::from_str::<Request>(&ask("")).is_ok(), "{op}");
            let bad = ask(&format!(",{extra}"));
            assert!(serde_json::from_str::<Request>(&bad).is_err(), "{bad}");
        }
    }
    // The end always says which look it was asked on.
    let blind = r#"{"op":"outside_end","harness":"omp","session_id":"s1"}"#;
    assert!(serde_json::from_str::<Request>(blind).is_err());
}

/// A row whose label, pin and title are known, and the plain
/// `session_info` golden: a row without the three keys (an older runner, a
/// stale socket) reads as "not known", never as "not set".
#[test]
fn session_info_meta_matches_golden_and_an_older_row_has_none() {
    let bytes = read_golden("session_info_meta.json");
    let info: SessionInfo =
        serde_json::from_slice(&bytes).expect("deserialize session_info_meta.json");
    assert_eq!(
        info.meta,
        Some(TermMeta {
            label: Some("release #{pane_pid}".to_string()),
            pinned: true,
            title: None,
        })
    );
    let out = serde_json::to_vec(&info).expect("serialize session_info_meta.json");
    assert_eq!(out, bytes, "session_info_meta golden");

    let old: SessionInfo =
        serde_json::from_slice(&read_golden("session_info.json")).expect("an older runner's row");
    assert_eq!(old.meta, None);
}

#[test]
fn the_answer_of_a_copy_matches_its_golden() {
    let bytes = read_golden("way_copy_data.json");
    let data: kb_term::wire::WayCopyData = serde_json::from_slice(&bytes).unwrap();
    assert!(!data.reused);
    assert_eq!(serde_json::to_vec(&data).unwrap(), bytes);
}

/// The look of a row, the launch that asks for one and the answer to a change:
/// the closed word, and a flag that is there only when it is true.
#[test]
fn look_goldens_match_and_an_older_row_has_none() {
    use kb_term::wire::{Look, LookData};
    let bytes = read_golden("session_info_look.json");
    let info: SessionInfo = serde_json::from_slice(&bytes).expect("session_info_look.json");
    assert_eq!((info.look, info.look_follows), (Some(Look::Light), true));
    assert_eq!(serde_json::to_vec(&info).unwrap(), bytes);
    let old: SessionInfo =
        serde_json::from_slice(&read_golden("session_info.json")).expect("an older runner's row");
    assert_eq!((old.look, old.look_follows), (None, false));

    let bytes = read_golden("look_data.json");
    let data: LookData = serde_json::from_slice(&bytes).expect("look_data.json");
    let want = LookData {
        look: Look::Dark,
        changed: true,
    };
    assert_eq!(data, want);
    assert_eq!(serde_json::to_vec(&data).unwrap(), bytes);

    for (golden, look, own) in [
        ("req_launch_look.json", Some(Look::Light), true),
        ("req_launch.json", None, false),
    ] {
        let req: Request = serde_json::from_slice(&read_golden(golden)).expect(golden);
        assert!(
            matches!(req, Request::Launch { look: l, own_theme: o, .. } if (l, o) == (look, own)),
            "{golden}"
        );
    }
}

/// The new folder of a project: the closed words of its git repository, and a
/// request without `git`, which asks for none.
#[test]
fn folder_goldens_match() {
    use kb_term::wire::{FolderData, FolderGit};
    let bytes = read_golden("folder_data.json");
    let data: FolderData = serde_json::from_slice(&bytes).expect("folder_data.json");
    let want = FolderData {
        path: "/home/user/work/my-garden".to_string(),
        created: true,
        git: FolderGit::Made,
    };
    assert_eq!(data, want);
    assert_eq!(serde_json::to_vec(&data).unwrap(), bytes);

    let asks = |parent: &str, name: &str, git: bool| Request::MakeFolder {
        parent: parent.to_string(),
        name: name.to_string(),
        git,
    };
    let req: Request = serde_json::from_slice(&read_golden("req_make_folder.json")).unwrap();
    assert_eq!(req, asks("~/work", "my-garden", true));
    let plain = r#"{"op":"make_folder","parent":"/w","name":"a"}"#;
    let req: Request = serde_json::from_str(plain).unwrap();
    assert_eq!(req, asks("/w", "a", false));
}

#[test]
fn place_goldens_match() {
    use kb_term::wire::PlaceData;
    let copy = PlaceData {
        main: Some("/w/garden".to_string()),
        root: Some("/w/copies/login-page".to_string()),
        copy: Some("login-page".to_string()),
        branch: Some("fix/login".to_string()),
    };
    for (file, want) in [
        ("place_data.json", copy),
        ("place_data_no_git.json", PlaceData::default()),
    ] {
        let bytes = read_golden(file);
        let data: PlaceData = serde_json::from_slice(&bytes).expect(file);
        assert_eq!(data, want);
        assert_eq!(serde_json::to_vec(&data).unwrap(), bytes, "{file}");
    }
    let req: Request = serde_json::from_slice(&read_golden("req_place.json")).unwrap();
    let cwd = "/w/copies/login-page".to_string();
    assert_eq!(req, Request::Place { cwd });
}

#[test]
fn changed_goldens_match() {
    use kb_term::wire::ChangedData;
    let bytes = read_golden("changed_data.json");
    let data: ChangedData = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(data, ChangedData { files: Some(4) });
    assert_eq!(serde_json::to_vec(&data).unwrap(), bytes);
    let none = serde_json::to_string(&ChangedData { files: None }).unwrap();
    assert_eq!(none, "{}", "in no repository");
    let req: Request = serde_json::from_slice(&read_golden("req_changed.json")).unwrap();
    let cwd = "/w/copies/login-page".to_string();
    assert_eq!(req, Request::Changed { cwd });
}

#[test]
fn clone_goldens_match() {
    use kb_term::wire::{
        CloneAct, CloneActData, CloneData, CloneLookData, CloneLookState, CloneState, CloneStep,
        CloneWhy, ClonesData, MyRepo, MyReposData, MyReposState,
    };
    fn same<T>(file: &str, want: &T)
    where
        T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
    {
        let bytes = read_golden(file);
        let data: T = serde_json::from_slice(&bytes).expect(file);
        assert_eq!(&data, want, "{file}");
        assert_eq!(serde_json::to_vec(&data).unwrap(), bytes, "{file}");
    }
    let some = |s: &str| Some(s.to_string());
    let ready = CloneLookData {
        state: CloneLookState::Ready,
        label: some("acme/garden"),
        name: some("garden-2"),
        folder: some("/w/garden-2"),
        taken: some("garden"),
        there: some("/w/garden"),
        branch: None,
        pull: Some(12),
    };
    same("clone_look_data.json", &ready);
    let password = CloneLookData {
        state: CloneLookState::Password,
        label: None,
        name: None,
        folder: None,
        taken: None,
        there: None,
        branch: None,
        pull: None,
    };
    same("clone_look_data_password.json", &password);
    let making = CloneData {
        key: "0f2ced58-12fa-4c1e".to_string(),
        state: CloneState::Making,
        label: "acme/garden".to_string(),
        address: "https://github.com/acme/garden".to_string(),
        harness: "claude".to_string(),
        folder: some("/w/garden"),
        branch: None,
        latest: false,
        modules: false,
        step: Some(CloneStep::Getting),
        percent: Some(45),
        bytes: Some(13_107_200),
        large: false,
        why: None,
        left: None,
        waits: true,
        term: None,
        not_started: None,
        message: true,
    };
    let failed = CloneData {
        key: "0f2ced58-12fa-4c1f".to_string(),
        state: CloneState::Failed,
        label: "acme/site".to_string(),
        address: "git@example.org:acme/site.git".to_string(),
        harness: "omp".to_string(),
        folder: None,
        latest: true,
        modules: true,
        step: None,
        percent: None,
        bytes: None,
        why: Some(CloneWhy::NoKey),
        left: some("/w/.kb-clone-0f2ced58-12fa-4c"),
        waits: false,
        message: false,
        ..making.clone()
    };
    let made = CloneData {
        state: CloneState::Made,
        branch: some("main"),
        step: None,
        percent: None,
        waits: false,
        message: false,
        ..making.clone()
    };
    let clones = vec![making, failed];
    same("clones_data.json", &ClonesData { clones });
    let answer = CloneActData {
        row: made,
        launch: some(r#"{"harness":"claude"}"#),
        text: some("Read the README."),
    };
    same("clone_act_data.json", &answer);
    let repos = vec![MyRepo {
        name: "acme/garden".to_string(),
        private: true,
        kib: 420,
    }];
    let state = MyReposState::Ready;
    same("my_repos_data.json", &MyReposData { state, repos });
    let req: Request = serde_json::from_slice(&read_golden("req_clone_act.json")).unwrap();
    let act = CloneAct::Again {
        new_key: "0f2ced58-12fa-4c1f".to_string(),
        latest: true,
    };
    let key = "0f2ced58-12fa-4c1e".to_string();
    assert_eq!(req, Request::CloneAct { key, act });
}

#[test]
fn separate_copy_goldens_match() {
    use kb_term::wire::{CopyPlanData, CopyPlanState, OwnCopyData, OwnCopyState, OwnCopyWhy};
    let some = |s: &str| Some(s.to_string());
    let ready = CopyPlanData {
        state: CopyPlanState::Ready,
        main: some("/w/garden"),
        name: some("login-page"),
        from: some("main"),
        changed: Some(4),
    };
    let none = CopyPlanData {
        state: CopyPlanState::NotARepo,
        main: None,
        name: None,
        from: None,
        changed: None,
    };
    for (file, want) in [
        ("copy_plan_data.json", ready),
        ("copy_plan_data_not_a_repo.json", none),
    ] {
        let bytes = read_golden(file);
        let data: CopyPlanData = serde_json::from_slice(&bytes).expect(file);
        assert_eq!(data, want);
        assert_eq!(serde_json::to_vec(&data).unwrap(), bytes, "{file}");
    }
    let made = OwnCopyData {
        state: OwnCopyState::Made,
        folder: some("/w/.worktrees/garden/login-page"),
        cwd: some("/w/.worktrees/garden/login-page/site"),
        branch: some("login-page"),
        from: some("main"),
        local_notes: true,
        why: None,
    };
    let failed = OwnCopyData {
        state: OwnCopyState::Failed,
        cwd: None,
        local_notes: false,
        why: Some(OwnCopyWhy::Slow),
        ..made.clone()
    };
    for (file, want) in [
        ("own_copy_data.json", made),
        ("own_copy_data_failed.json", failed),
    ] {
        let bytes = read_golden(file);
        let data: OwnCopyData = serde_json::from_slice(&bytes).expect(file);
        assert_eq!(data, want);
        assert_eq!(serde_json::to_vec(&data).unwrap(), bytes, "{file}");
    }
    let bytes = read_golden("fs_changes_data_own_copy.json");
    let data: FsChangesData = serde_json::from_slice(&bytes).expect("own copy");
    assert_eq!(serde_json::to_vec(&data).unwrap(), bytes);
    let own = data.place.unwrap().own_copy.unwrap();
    assert_eq!((own.main_branch, own.remote), (some("main"), true));
}

#[test]
fn meta_data_matches_golden() {
    let bytes = read_golden("meta_data.json");
    let data: MetaData = serde_json::from_slice(&bytes).expect("deserialize meta_data.json");
    assert_eq!(
        data,
        MetaData {
            label: None,
            pinned: true
        }
    );
    let out = serde_json::to_vec(&data).expect("serialize meta_data.json");
    assert_eq!(out, bytes, "meta_data golden");
}

#[test]
fn search_data_matches_golden() {
    let bytes = read_golden("search_data.json");
    let data: SearchData = serde_json::from_slice(&bytes).expect("deserialize search_data.json");
    assert_eq!(
        data,
        SearchData {
            terms: vec![SearchTerm {
                id: "abcd1234".to_string(),
                hits: vec![SearchHit {
                    text: "curl: (7) connection refused".to_string(),
                    from_end: 12,
                }],
                more: false,
            }],
            searched: 2,
            skipped: 1,
        }
    );
    let out = serde_json::to_vec(&data).expect("serialize search_data.json");
    assert_eq!(out, bytes, "search_data golden");
}

#[test]
fn exists_data_matches_golden() {
    let bytes = read_golden("exists_data.json");
    let data: ExistsData = serde_json::from_slice(&bytes).expect("deserialize exists_data.json");
    assert_eq!(data, ExistsData { exists: true });
    let out = serde_json::to_vec(&data).expect("serialize exists_data.json");
    assert_eq!(out, bytes, "exists_data golden");
}
