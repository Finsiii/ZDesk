use zdesk_core::protocol::Input;

#[test]
fn control_message_rejects_unknown_commands_and_bad_coordinates() {
    assert!(Input::decode(br#"{"move":{"x":-1,"y":0}}"#).is_err());
    assert!(Input::decode(br#"{"move":{"x":1.5,"y":0}}"#).is_err());
    assert!(Input::decode(br#"{"shell":"pwd"}"#).is_err());
    assert!(Input::decode(&[b' '; 257]).is_err());
}

#[test]
fn valid_control_message_round_trips() {
    let input = Input::Move { x: 21, y: 90 };
    assert_eq!(Input::decode(&input.encode().unwrap()).unwrap(), input);
}
