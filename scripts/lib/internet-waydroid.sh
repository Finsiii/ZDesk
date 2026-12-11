internet_signal=
internet_turn=

internet_cleanup() {
    local pid
    for pid in "$internet_signal" "$internet_turn"; do
        if [[ -n "$pid" ]]; then
            kill "$pid" 2>/dev/null || true
            wait "$pid" 2>/dev/null || true
        fi
    done
}

internet_wait() {
    local log=$1 marker=$2
    for _ in {1..100}; do
        if grep -q "$marker" "$log"; then return; fi
        sleep 0.1
    done
    cat "$log"
    return 1
}

internet_broker() {
    target/debug/zdesk-signaling --bind "$1" --identity "$fixture/signal.key" \
        --routes "$fixture/routes.json" >"$fixture/signal.log" 2>&1 &
    internet_signal=$!
    internet_wait "$fixture/signal.log" 'rendezvous listening'
}

fixture_internet() {
    local bridge=$1 guest=$2 mode=$3 host_peer= client_peer=
    ip -o -4 addr show dev waydroid0 | awk '{split($4, a, "/");print a[1]}' | grep -Fx "$bridge" >/dev/null
    if [[ "$mode" == direct ]]; then
        host_peer="$guest"
        client_peer="$bridge"
    fi
    target/debug/zdesk-client identity "$fixture/signal.key" >"$fixture/signal.cert"
    python scripts/lib/internet-fixture.py "$fixture" "$bridge" "$host_peer" "$client_peer"
    local turnserver
    turnserver="$(command -v "${ZDESK_TEST_TURNSERVER:-turnserver}")"
    env "LD_LIBRARY_PATH=${ZDESK_TEST_TURN_LIBS:-}${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" \
        "$turnserver" -c "$fixture/turn.conf" >"$fixture/turn.log" 2>&1 &
    internet_turn=$!
    internet_wait "$fixture/turn.log" 'Relay ports initialization done'
    internet_broker "$bridge:0"
    fixture_address="$(sed -n 's/^ZDesk rendezvous listening on //p' "$fixture/signal.log" | head -1)"
    target/debug/zdesk-host serve --rendezvous "$fixture_address" \
        --internet-profile "$fixture/host.json" --identity "$fixture/host.key" --controller "$fixture/client.cert" \
        --x11-display "$DISPLAY" --width "$fixture_width" --height "$fixture_height" \
        --fps "${ZDESK_TEST_FPS:-30}" --encoder "${ZDESK_TEST_ENCODER:-software}" \
        --profile "${ZDESK_TEST_PROFILE:-fixed}" >"$fixture/host.log" 2>&1 &
    fixture_host=$!
    internet_wait "$fixture/host.log" 'rendezvous registered'
}
