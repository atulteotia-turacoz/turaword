use super::*;

const MASK: Option<[u8; 4]> = Some([0x37, 0xfa, 0x21, 0x3d]);

fn server() -> Decoder {
    Decoder::new(Role::Server, 1024)
}

#[test]
fn the_accept_key_matches_the_rfc_example() {
    // RFC 6455 §1.3's own example.
    assert_eq!(accept_key("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
}

#[test]
fn a_masked_text_frame_round_trips_and_arrives_whole_from_pieces() {
    let bytes = encode(Opcode::Text, "héllo".as_bytes(), MASK);
    let mut d = server();
    // One byte at a time: nothing until the frame is complete.
    for (i, b) in bytes.iter().enumerate() {
        d.push(&[*b]);
        let got = d.next_message().unwrap();
        if i + 1 < bytes.len() {
            assert_eq!(got, None);
        } else {
            assert_eq!(got, Some(Message::Text("héllo".into())));
        }
    }
}

#[test]
fn lengths_in_both_extended_forms_decode() {
    for n in [126usize, 65535, 65536, 900] {
        let payload = vec![b'a'; n];
        let mut d = Decoder::new(Role::Client, 1 << 20);
        d.push(&encode(Opcode::Binary, &payload, None));
        assert_eq!(d.next_message().unwrap(), Some(Message::Binary(payload)));
    }
}

#[test]
fn an_oversized_length_is_refused_before_its_payload_arrives() {
    let mut d = server();
    // A 64-bit length of 1 TiB with no payload behind it.
    let mut frame = vec![0x82, 0x80 | 127];
    frame.extend_from_slice(&(1u64 << 40).to_be_bytes());
    d.push(&frame);
    assert_eq!(d.next_message(), Err(WsError::TooLarge(1 << 40)));
    // The top bit of the 64-bit length must be clear.
    let mut d = server();
    let mut frame = vec![0x82, 0x80 | 127];
    frame.extend_from_slice(&u64::MAX.to_be_bytes());
    d.push(&frame);
    assert_eq!(d.next_message(), Err(WsError::BadLength));
}

#[test]
fn a_fragmented_message_cannot_grow_past_the_cap() {
    let mut d = Decoder::new(Role::Server, 10);
    let mut first = encode(Opcode::Text, b"123456", MASK);
    first[0] &= 0x7F; // not fin
    let more = encode(Opcode::Continuation, b"789012", MASK);
    d.push(&first);
    d.push(&more);
    assert!(matches!(d.next_message(), Err(WsError::TooLarge(_))));
}

#[test]
fn unknown_opcodes_and_reserved_bits_are_refused() {
    for op in [0x3u8, 0x7, 0xB, 0xF] {
        let mut d = server();
        d.push(&[0x80 | op, 0x80, 0, 0, 0, 0]);
        assert_eq!(d.next_message(), Err(WsError::BadOpcode(op)), "opcode {op:#x}");
    }
    let mut d = server();
    d.push(&[0x80 | 0x40 | 0x1, 0x80, 0, 0, 0, 0]);
    assert_eq!(d.next_message(), Err(WsError::ReservedBits));
}

#[test]
fn a_server_refuses_unmasked_client_frames_and_a_client_refuses_masked_ones() {
    let mut d = server();
    d.push(&encode(Opcode::Text, b"hi", None));
    assert_eq!(d.next_message(), Err(WsError::Masking));
    let mut d = Decoder::new(Role::Client, 1024);
    d.push(&encode(Opcode::Text, b"hi", MASK));
    assert_eq!(d.next_message(), Err(WsError::Masking));
}

#[test]
fn control_frames_must_be_short_and_whole() {
    let mut d = server();
    d.push(&encode(Opcode::Ping, &[0; 126], MASK));
    assert_eq!(d.next_message(), Err(WsError::BadControl));
    let mut d = server();
    let mut ping = encode(Opcode::Ping, b"x", MASK);
    ping[0] &= 0x7F;
    d.push(&ping);
    assert_eq!(d.next_message(), Err(WsError::BadControl));
}

#[test]
fn a_ping_between_fragments_comes_out_first_and_the_message_still_completes() {
    let mut d = server();
    let mut first = encode(Opcode::Text, b"ab", MASK);
    first[0] &= 0x7F;
    d.push(&first);
    d.push(&encode(Opcode::Ping, b"p", MASK));
    d.push(&encode(Opcode::Continuation, b"cd", MASK));
    assert_eq!(d.next_message().unwrap(), Some(Message::Ping(b"p".to_vec())));
    assert_eq!(d.next_message().unwrap(), Some(Message::Text("abcd".into())));
}

#[test]
fn stray_continuations_and_interleaved_starts_are_refused() {
    let mut d = server();
    d.push(&encode(Opcode::Continuation, b"x", MASK));
    assert_eq!(d.next_message(), Err(WsError::BadFragment));
    let mut d = server();
    let mut first = encode(Opcode::Text, b"a", MASK);
    first[0] &= 0x7F;
    d.push(&first);
    d.push(&encode(Opcode::Text, b"b", MASK));
    assert_eq!(d.next_message(), Err(WsError::BadFragment));
}

#[test]
fn text_that_is_not_utf8_is_refused() {
    let mut d = server();
    d.push(&encode(Opcode::Text, &[0xff, 0xfe], MASK));
    assert_eq!(d.next_message(), Err(WsError::BadUtf8));
}

#[test]
fn a_close_frame_carries_its_code_and_a_long_reason_is_cut_to_fit() {
    let mut d = Decoder::new(Role::Client, 1024);
    d.push(&encode_close(1008, &"é".repeat(200), None));
    match d.next_message().unwrap() {
        Some(Message::Close(Some(1008), reason)) => assert!(reason.len() <= 123 && reason.starts_with('é')),
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_handshake_accepts_a_proper_upgrade_and_refuses_others() {
    let key = client_key([7; 16]);
    let req = client_request("example.org", "/v1/docs", &key);
    let end = head_end(req.as_bytes()).unwrap();
    let parsed = parse_request(&req.as_bytes()[..end]).unwrap();
    assert_eq!(parsed.path, "/v1/docs");
    check_response(accept_response(&parsed.key).as_bytes(), &key).unwrap();
    assert!(check_response(accept_response("other").as_bytes(), &key).is_err());
    assert!(parse_request(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").is_err());
    let short_key = req.replace(&key, "c2hvcnQ=");
    assert!(parse_request(short_key.as_bytes()).is_err());
}
