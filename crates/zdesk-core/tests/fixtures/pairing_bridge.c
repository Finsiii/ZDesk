#include <assert.h>
#include <stdint.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

static int64_t live_node;
static int64_t nodes_started;
static int first_node_dials;
static int refreshes;
static char saved_config[8192];

int64_t zdesk_tsnet_start(const char *config, uint8_t *address) {
    assert(live_node == 0);
    if (nodes_started == 0) {
        assert(strlen(config) < sizeof(saved_config));
        strcpy(saved_config, config);
    } else {
        assert(nodes_started == 1);
        assert(strcmp(config, saved_config) == 0);
    }
    const uint8_t ip[] = {100, 64, 0, 1};
    memcpy(address, ip, sizeof(ip));
    live_node = ++nodes_started;
    return live_node;
}

void zdesk_tsnet_close(int64_t node) {
    assert(node == live_node);
    live_node = 0;
}

void zdesk_tsnet_refresh_route(int64_t node) {
    assert(node == 1 && node == live_node && first_node_dials == 1);
    refreshes++;
}

int zdesk_tsnet_dial(int64_t node, const char *address) {
    assert(node == live_node && strcmp(address, "100.64.0.2:47950") == 0);
    if (node == 1) {
        first_node_dials++;
        return -2;
    }
    assert(node == 2 && first_node_dials == 2 && refreshes == 1);
    int sockets[2];
    assert(socketpair(AF_UNIX, SOCK_STREAM, 0, sockets) == 0);
    const uint8_t marker = 2;
    assert(write(sockets[1], &marker, sizeof(marker)) == sizeof(marker));
    close(sockets[1]);
    return sockets[0];
}

int64_t zdesk_tsnet_listen(int64_t node, uint16_t port) { return -1; }
int zdesk_tsnet_accept(int64_t listener, uint8_t *address) { return -1; }
void zdesk_tsnet_close_listener(int64_t listener) {}
int zdesk_tsnet_udp(int64_t node, const uint8_t *address, uint16_t *port) { return -1; }
int zdesk_tsnet_path(int64_t node, const uint8_t *address) { return 0; }
