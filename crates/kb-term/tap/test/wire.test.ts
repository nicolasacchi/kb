// Wire goldens (T7 test 2): every golden in the SHARED directory round-trips
// byte-identically (decode -> re-encode). The Rust side iterates the same
// directory in tests/wire_golden.rs, so both languages agree byte for byte.
import { test, expect } from 'bun:test';
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import {
  type ClientFrame,
  EnvelopeDecoder,
  decodeBinaryFrame,
  decodeTextFrame,
  encodeBinaryFrame,
  encodeClientFrame,
  encodeControlMessage,
  encodeEnvelope,
  encodeServerFrame,
  encodeStatsResponse,
  ENV_BINARY,
  ENV_CONTROL,
  ENV_TEXT,
  FrameError,
  MAX_ENVELOPE_LEN,
  type ServerFrame,
  type TextFrame,
} from '../src/wire.ts';

const GOLDEN = join(import.meta.dir, '../../tests/golden');
const enc = (s: string) => new TextEncoder().encode(s);

function goldenBytes(name: string): Buffer {
  return readFileSync(join(GOLDEN, name));
}

/** Decode a text frame whose kind the tap must know. */
function knownFrame(raw: string): Extract<TextFrame, { kind: 'known' }>['frame'] {
  const decoded = decodeTextFrame(raw);
  if (decoded.kind !== 'known') throw new Error(`not a known frame: ${raw}`);
  return decoded.frame;
}

const SERVER = ['sframe_hello', 'sframe_profile', 'sframe_imagedef', 'sframe_seed', 'sframe_resize', 'sframe_sizechanged', 'sframe_gfxreset', 'sframe_exit', 'sframe_clipboard', 'sframe_error'];
const CLIENT = ['cframe_resumefrom', 'cframe_takesize', 'cframe_input', 'cframe_ping'];
const ENVELOPE = ['env_ssc_text', 'env_ssc_binary', 'env_control'];
// Control + request/response/session goldens land with merged units; the
// shared dir is asserted in full so both language mirrors pin the same set.
const CONTROL = ['ctrl_viewer_open', 'ctrl_viewer_close', 'ctrl_typed', 'ctrl_stats'];
const REQUEST = ['req_list', 'req_launch', 'req_kill', 'req_resize', 'req_ping', 'req_paste', 'req_enter', 'req_keys', 'req_history', 'req_read', 'req_take_size', 'req_media', 'req_grid', 'req_release_size', 'req_viewer_close', 'req_viewer_open', 'req_stream', 'req_stream_resume', 'req_upload', 'req_upload_begin', 'req_upload_append', 'req_upload_commit', 'req_upload_abort', 'req_upload_remove', 'req_fs_ls', 'req_fs_get', 'req_fs_diff', 'req_fs_diff_base', 'req_fs_changes', 'req_fs_changes_copy', 'req_fs_diff_copy', 'req_fs_copies', 'req_fs_recent', 'req_fs_doc', 'req_term_sessions', 'req_session_holders', 'req_outside_check', 'req_outside_end', 'req_usage_limits', 'req_turns', 'req_turn_act', 'req_fs_tail', 'req_fs_tail_window', 'req_fs_ls_browse', 'req_fs_get_browse', 'req_typed', 'req_exec', 'req_exec_timeout', 'req_exists', 'req_set_meta', 'req_set_meta_pin', 'req_set_look', 'req_copy', 'req_copy_whole', 'req_swap', 'req_swapped', 'req_make_folder', 'req_place', 'req_changed', 'req_copy_plan', 'req_make_copy', 'req_clone_look', 'req_make_clone', 'req_clones', 'req_clone_act', 'req_clone_act_message', 'req_my_repos', 'req_launch_look', 'req_search', 'req_stream_history', 'req_stream_profile', 'req_fs_agents', 'req_fs_tail_agent', 'req_fs_tail_nested', 'req_fs_tail_journal', 'req_fs_tail_run'];

test('wire_server_goldens_roundtrip_byte_identical', () => {
  for (const name of SERVER) {
    const bytes = goldenBytes(`${name}.json`);
    const text = bytes.toString('utf-8');
    const re = encodeServerFrame(knownFrame(text) as ServerFrame);
    expect(re, name).toBe(text);
    expect(Buffer.from(re, 'utf-8').equals(Buffer.from(bytes)), name).toBe(true);
  }
});

test('wire_client_goldens_roundtrip_byte_identical', () => {
  for (const name of CLIENT) {
    const text = goldenBytes(`${name}.json`).toString('utf-8');
    expect(encodeClientFrame(knownFrame(text) as ClientFrame), name).toBe(text);
  }
});

test('wire_envelope_goldens_roundtrip_byte_identical', () => {
  for (const name of ENVELOPE) {
    const hex = goldenBytes(`${name}.hex`).toString('utf-8').trim();
    const bytes = Buffer.from(hex, 'hex');
    const dec = new EnvelopeDecoder();
    const envs = dec.push(new Uint8Array(bytes));
    expect(envs.length, name).toBe(1);
    const re = encodeEnvelope(envs[0].kind, envs[0].body);
    expect(Buffer.from(re).toString('hex'), name).toBe(hex);
  }
});

test('wire_envelope_split_frame_needs_all_bytes', () => {
  const env = encodeEnvelope(ENV_TEXT, enc('{"t":"ping"}'));
  const dec = new EnvelopeDecoder();
  expect(dec.push(env.subarray(0, 3))).toEqual([]);
  expect(dec.push(env.subarray(3, 6))).toEqual([]);
  const done = dec.push(env.subarray(6));
  expect(done.length).toBe(1);
  expect(done[0].body).toEqual(enc('{"t":"ping"}'));
});

test('wire_golden_directory_is_complete', () => {
  const actual = readdirSync(GOLDEN).sort();
  const expected = [...SERVER.map((n) => `${n}.json`), ...CLIENT.map((n) => `${n}.json`), ...CONTROL.map((n) => `${n}.json`), ...REQUEST.map((n) => `${n}.json`), 'resp_ok.json', 'resp_list.json', 'resp_err.json', 'session_info.json', 'session_info_look.json', 'look_data.json', 'way_copy_data.json', 'folder_data.json', 'place_data.json', 'place_data_no_git.json', 'changed_data.json', 'copy_plan_data.json', 'copy_plan_data_not_a_repo.json', 'own_copy_data.json', 'own_copy_data_failed.json', 'clone_look_data.json', 'clone_look_data_password.json', 'clones_data.json', 'clone_act_data.json', 'my_repos_data.json', 'upload_data.json', 'file_data.json', 'upload_remove_data.json', 'fs_ls_data.json', 'fs_get_data.json', 'fs_diff_data.json', 'fs_changes_data.json', 'fs_changes_data_place.json', 'fs_changes_data_own_copy.json', 'fs_copies_data.json', 'fs_recent_data.json', 'term_sessions_data.json', 'session_holders_data.json', 'outside_check_data.json', 'outside_end_data.json', 'usage_limits_data.json', 'turns_data.json', 'fs_tail_data.json', 'fs_agents_data.json', 'exec_data.json', 'exec_data_timed_out.json', 'exists_data.json', 'search_data.json', 'session_info_meta.json', 'meta_data.json', ...ENVELOPE.map((n) => `${n}.hex`)].sort();
  expect(actual).toEqual(expected);
});

test('wire_binary_frame_roundtrip_and_negatives', () => {
  const ff = encodeBinaryFrame(0x0102, enc('hi'));
  expect(Array.from(ff)).toEqual([0, 0, 0, 0, 0, 0, 1, 2, 104, 105]);
  const back = decodeBinaryFrame(ff);
  expect(back.offset).toBe(0x0102);
  expect(back.payload).toEqual(enc('hi'));
  expect(() => decodeBinaryFrame(new Uint8Array(7))).toThrow(FrameError);
  const tooBig = new Uint8Array(8);
  new DataView(tooBig.buffer).setBigUint64(0, 1n << 53n);
  expect(() => decodeBinaryFrame(tooBig)).toThrow(FrameError);
  const max = new Uint8Array(8);
  new DataView(max.buffer).setBigUint64(0, (1n << 53n) - 1n);
  expect(decodeBinaryFrame(max).offset).toBe(Number((1n << 53n) - 1n));
  expect(() => encodeBinaryFrame(2 ** 53, enc('x'))).toThrow(FrameError);
});

test('wire_unknown_t_preserved_raw_not_error', () => {
  const raw = '{"t":"future-kind","x":[1,2,3]}';
  const decoded = decodeTextFrame(raw);
  expect(decoded.kind).toBe('unknown');
  expect(decoded.kind === 'unknown' && decoded.raw).toBe(raw);
});

test('wire_malformed_json_and_missing_t_are_errors', () => {
  expect(() => decodeTextFrame('{"t":"ping"')).toThrow(FrameError);
  expect(() => decodeTextFrame('not json')).toThrow(FrameError);
  expect(() => decodeTextFrame('[1,2,3]')).toThrow(FrameError);
  expect(() => decodeTextFrame('{"x":1}')).toThrow(FrameError);
});

test('wire_envelope_negatives', () => {
  expect(() => encodeEnvelope(9, enc('x'))).toThrow(FrameError);
  const dec = new EnvelopeDecoder();
  expect(() => dec.push(new Uint8Array([0, 0, 0, 0, 0]))).toThrow(FrameError);
  const dec2 = new EnvelopeDecoder();
  expect(() => dec2.push(new Uint8Array([0, 0, 0, 2, 9, 65]))).toThrow(FrameError);
});

test('wire_control_and_stats_encode_shapes', () => {
  expect(encodeControlMessage({ t: 'viewer-open', viewer: 'v1', profile: 'desktop', resume: null })).toBe(
    '{"t":"viewer-open","viewer":"v1","profile":"desktop","resume":null}',
  );
  expect(encodeControlMessage({ t: 'viewer-open', viewer: 'v1', profile: 'phone', resume: { offset: 5, mseq: 2, epoch: 'ab' } })).toBe(
    '{"t":"viewer-open","viewer":"v1","profile":"phone","resume":{"offset":5,"mseq":2,"epoch":"ab"}}',
  );
  expect(encodeControlMessage({ t: 'viewer-close', viewer: 'v1' })).toBe('{"t":"viewer-close","viewer":"v1"}');
  expect(encodeControlMessage({ t: 'typed', viewer: 'v1' })).toBe('{"t":"typed","viewer":"v1"}');
  expect(encodeControlMessage({ t: 'stats' })).toBe('{"t":"stats"}');
  expect(encodeStatsResponse({ t: 'stats', joins: 2, degradedJoins: 1, viewers: 3 })).toBe(
    '{"t":"stats","joins":2,"degradedJoins":1,"viewers":3}',
  );
});

test('wire_environment_envelope_kinds_numbered', () => {
  expect([ENV_TEXT, ENV_BINARY, ENV_CONTROL]).toEqual([0, 1, 2]);
});

test('wire_known_frames_validate_required_fields_and_types', () => {
  // Missing fields reject (lock-step with Rust decode_text_frame).
  expect(() => decodeTextFrame('{"t":"hello","proto":"kb-term/1","session":"s"}')).toThrow(FrameError);
  expect(() => decodeTextFrame('{"t":"seed","offset":1000}')).toThrow(FrameError);
  expect(() => decodeTextFrame('{"t":"resumefrom","offset":1000,"epoch":"e"}')).toThrow(FrameError);
  expect(() => decodeTextFrame('{"t":"hello","proto":"kb-term/1","session":"s","epoch":"e","harness":"future","bound_sid":null}')).toThrow(FrameError);
  // Wrong types reject (no silent coercion).
  expect(() => decodeTextFrame('{"t":"seed","offset":1000,"len":"4"}')).toThrow(FrameError);
  expect(() => decodeTextFrame('{"t":"seed","offset":1000.5,"len":4}')).toThrow(FrameError);
  expect(() => decodeTextFrame('{"t":"resumefrom","offset":"1000","mseq":0,"epoch":"e"}')).toThrow(FrameError);
  // The history a viewer asks for is optional, and a count.
  const open = (extra: string) => `{"t":"viewer-open","viewer":"v1","profile":"desktop","resume":null${extra}}`;
  for (const extra of ['', ',"history":null', ',"history":0', ',"history":2000']) {
    expect(decodeTextFrame(open(extra)).kind, extra).toBe('known');
  }
  for (const extra of [',"history":-1', ',"history":1.5', ',"history":"2000"', ',"history":4294967296', ',"lines":2000']) {
    expect(() => decodeTextFrame(open(extra)), extra).toThrow(FrameError);
  }
  // Client + control frames reject unknown fields (deny_unknown_fields).
  expect(() => decodeTextFrame('{"t":"resumefrom","offset":1000,"mseq":0,"epoch":"e","extra":1}')).toThrow(FrameError);
  expect(() => decodeTextFrame('{"t":"ping","extra":1}')).toThrow(FrameError);
  // Server frames tolerate unknown fields (Rust ServerFrame has no deny).
  expect(decodeTextFrame('{"t":"hello","proto":"kb-term/1","session":"s","epoch":"e","harness":"omp","bound_sid":null,"extra":1}').kind).toBe('known');
});

test('wire_envelope_length_capped_at_max_envelope_len_in_both_directions', () => {
  const ok = encodeEnvelope(ENV_TEXT, new Uint8Array(MAX_ENVELOPE_LEN - 1));
  expect(ok.length).toBe(4 + MAX_ENVELOPE_LEN);
  expect(() => encodeEnvelope(ENV_TEXT, new Uint8Array(MAX_ENVELOPE_LEN))).toThrow(FrameError);
  // Streaming: a header claiming MAX_ENVELOPE_LEN + 1 fails on the header alone.
  const dec = new EnvelopeDecoder();
  const hdr = new Uint8Array(4);
  new DataView(hdr.buffer).setUint32(0, MAX_ENVELOPE_LEN + 1);
  expect(() => dec.push(hdr)).toThrow(FrameError);
  // A length-exact maximum envelope split across pushes still decodes.
  const dec2 = new EnvelopeDecoder();
  expect(dec2.push(ok.subarray(0, 10))).toEqual([]);
  const done = dec2.push(ok.subarray(10));
  expect(done.length).toBe(1);
  expect(done[0].body.length).toBe(MAX_ENVELOPE_LEN - 1);
});

// Golden-style lock-step vectors: serde treats a missing Option<T> field as
// None, so TS must accept these frames (rust decode_text_frame does) rather
// than rejecting them as bad-frame.
test('wire_missing_optional_fields_accepted_like_rust', () => {
  expect(decodeTextFrame('{"t":"hello","proto":"kb-term/1","session":"s","epoch":"e","harness":"omp"}').kind).toBe('known');
  // The small terminal of a run: only kb-tap and the page know it.
  expect(decodeTextFrame('{"t":"hello","proto":"kb-term/1","session":"s","epoch":"e","harness":"run"}').kind).toBe('known');
  expect(
    decodeTextFrame('{"t":"profile","xterm":"6.0.0","serialize":"0.14.0","width":"unicode-graphemes@0.4.0","image":"0.9.0","cols":120,"rows":40,"scrollback":50000,"scroll_on_erase_in_display":true,"cell_px_w":9,"cell_px_h":18}').kind,
  ).toBe('known');
  expect(decodeTextFrame('{"t":"exit","seq":10,"offset":1234}').kind).toBe('known');
  expect(decodeTextFrame('{"t":"viewer-open","viewer":"v1","profile":"desktop"}').kind).toBe('known');
  // Wrong types for those fields still reject: only absence means None.
  expect(() => decodeTextFrame('{"t":"hello","proto":"kb-term/1","session":"s","epoch":"e","harness":"omp","bound_sid":5}')).toThrow(FrameError);
  expect(() => decodeTextFrame('{"t":"exit","seq":10,"code":"1","offset":1234}')).toThrow(FrameError);
  expect(() => decodeTextFrame('{"t":"viewer-open","viewer":"v1","profile":"desktop","resume":"x"}')).toThrow(FrameError);
  // The hello's viewer id is optional (older taps omit it), but a present one must be a string.
  expect(decodeTextFrame('{"t":"hello","proto":"kb-term/1","session":"s","epoch":"e","harness":"omp","bound_sid":null,"viewer":"ws-abc"}').kind).toBe('known');
  expect(() => decodeTextFrame('{"t":"hello","proto":"kb-term/1","session":"s","epoch":"e","harness":"omp","bound_sid":null,"viewer":5}')).toThrow(FrameError);
});

// Every ServerFrame seq/offset field plus profile.image used to carry a
// Rust serde default; those defaults are dropped so a missing field is a
// bad-frame on BOTH sides (mirrors the Rust
// decode_text_frame_rejects_missing_required_fields vectors).
test('wire_missing_marker_fields_rejected_like_rust', () => {
  const sha = 'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855';
  const cases = [
    `{"t":"imagedef","id":1,"gen":1,"sha256":"${sha}","mime":"image/png","w":1,"h":1,"cols":1,"rows":1,"offset":1}`,
    `{"t":"imagedef","seq":1,"id":1,"gen":1,"sha256":"${sha}","mime":"image/png","w":1,"h":1,"cols":1,"rows":1}`,
    '{"t":"resize","cols":80,"rows":24}',
    '{"t":"resize","seq":1,"cols":80,"rows":24}',
    '{"t":"sizechanged","seq":1,"cols":80,"rows":24,"by":"v1"}',
    '{"t":"gfxreset","gen":1,"offset":1}',
    '{"t":"exit","code":0,"offset":1}',
    '{"t":"exit","seq":1,"code":0}',
    '{"t":"clipboard","data_b64":""}',
    '{"t":"profile","xterm":"6.0.0","serialize":"0.14.0","width":"unicode-graphemes@0.4.0","cols":120,"rows":40,"scrollback":50000,"scroll_on_erase_in_display":true,"cell_px_w":9,"cell_px_h":18,"theme":null}',
    // Partial nested resume: both sides require offset/mseq/epoch.
    '{"t":"viewer-open","viewer":"v1","profile":"desktop","resume":{}}',
    '{"t":"viewer-open","viewer":"v1","profile":"desktop","resume":{"offset":1}}',
  ];
  for (const raw of cases) {
    expect(() => decodeTextFrame(raw), raw).toThrow(FrameError);
  }
});

// Text-frame u64 offsets/seqs at or above 2^53 reject in both decoders
// (the Rust `decode_text_frame` post-deserialize cap mirrors this test).
test('wire_text_offsets_at_2pow53_rejected_like_rust', () => {
  const twoPow53 = 2 ** 53;
  expect(twoPow53).toBeGreaterThan(Number.MAX_SAFE_INTEGER);
  expect(() => decodeTextFrame(`{"t":"seed","offset":${twoPow53},"len":1}`)).toThrow(FrameError);
  expect(() => decodeTextFrame(`{"t":"seed","offset":0,"len":${twoPow53}}`)).toThrow(FrameError);
  expect(() => decodeTextFrame(`{"t":"resumefrom","offset":0,"mseq":${twoPow53},"epoch":"e"}`)).toThrow(FrameError);
  expect(() =>
    decodeTextFrame(`{"t":"viewer-open","viewer":"v1","profile":"desktop","resume":{"offset":${twoPow53},"mseq":0,"epoch":"e"}}`),
  ).toThrow(FrameError);
  expect(() => decodeTextFrame(`{"t":"clipboard","offset":${twoPow53},"data_b64":""}`)).toThrow(FrameError);
});

test('wire_pong_is_a_known_server_frame_and_hello_may_carry_the_capability_bit', () => {
  expect(encodeServerFrame(knownFrame('{"t":"pong"}') as ServerFrame)).toBe('{"t":"pong"}');
  expect(decodeTextFrame('{"t":"pong","extra":1}').kind).toBe('known');
  const base = '{"t":"hello","proto":"kb-term/1","session":"s","epoch":"e","harness":"omp","bound_sid":null';
  expect(decodeTextFrame(`${base},"pong":true}`).kind).toBe('known');
  expect(() => decodeTextFrame(`${base},"pong":"yes"}`)).toThrow(FrameError);
});

// The fields a newer tap adds are optional, so frames of an older tap stay
// valid; the frame an older client sees keeps its fields in the same order.
test('wire_seed_may_name_its_markers_and_say_it_is_partial_and_hello_may_offer_park', () => {
  expect(decodeTextFrame('{"t":"seed","offset":7,"len":3}').kind).toBe('known');
  expect(decodeTextFrame('{"t":"seed","offset":7,"len":3,"mseq":2,"partial":true}').kind).toBe('known');
  expect(encodeServerFrame({ t: 'seed', offset: 7, len: 3, mseq: 2 })).toBe('{"t":"seed","offset":7,"len":3,"mseq":2}');
  expect(() => decodeTextFrame('{"t":"seed","offset":7,"len":3,"mseq":"2"}')).toThrow(FrameError);
  expect(() => decodeTextFrame('{"t":"seed","offset":7,"len":3,"mseq":-1}')).toThrow(FrameError);
  expect(() => decodeTextFrame('{"t":"seed","offset":7,"len":3,"partial":1}')).toThrow(FrameError);
  const base = '{"t":"hello","proto":"kb-term/1","session":"s","epoch":"e","harness":"omp","bound_sid":null';
  expect(decodeTextFrame(`${base},"park":true}`).kind).toBe('known');
  expect(() => decodeTextFrame(`${base},"park":1}`)).toThrow(FrameError);
});

test('wire_park_and_unpark_are_client_frames_without_fields', () => {
  for (const t of ['park', 'unpark'] as const) {
    const raw = encodeClientFrame({ t });
    expect(raw).toBe(`{"t":"${t}"}`);
    expect(decodeTextFrame(raw).kind).toBe('known');
    expect(() => decodeTextFrame(`{"t":"${t}","extra":1}`)).toThrow(FrameError);
  }
});

