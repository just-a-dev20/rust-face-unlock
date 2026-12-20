// Linux-PAM bridge. The system manager owns the listening socket. One
// connection carries one verification for the account resolved by PAM.
#define _GNU_SOURCE
#include <pwd.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>
#include <security/pam_modules.h>
#include <security/pam_ext.h>
#include <systemd/sd-login.h>

static int local_sudo(uid_t uid)
{
    char *session = NULL, *seat = NULL;
    uid_t owner;
    int ok = sd_pid_get_session(0, &session) >= 0 &&
             sd_session_get_uid(session, &owner) >= 0 && owner == uid &&
             sd_session_is_active(session) > 0 && sd_session_is_remote(session) == 0 &&
             sd_session_get_seat(session, &seat) >= 0 && !strcmp(seat, "seat0");
    free(session);
    free(seat);
    return ok;
}

static int verify(pam_handle_t *pamh, int fd, uid_t uid, unsigned char kind)
{
    const struct sockaddr_un addr = {.sun_family = AF_UNIX, .sun_path = "/run/rust-face-unlock.sock"};
    const struct timeval timeout = {.tv_sec = 17};
    struct ucred peer;
    socklen_t len = sizeof(peer);
    const unsigned char request[] = {kind, uid >> 24, uid >> 16, uid >> 8, uid};

    if (setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof(timeout)) ||
        setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &timeout, sizeof(timeout)) ||
        connect(fd, (const struct sockaddr *)&addr, sizeof(addr)) ||
        getsockopt(fd, SOL_SOCKET, SO_PEERCRED, &peer, &len) ||
        len != sizeof(peer) || peer.uid != 0 ||
        send(fd, request, sizeof(request), MSG_NOSIGNAL) != sizeof(request))
        return PAM_AUTHINFO_UNAVAIL;

    for (int i = 0; i < 8; ++i) {
        char line[256];
        size_t n = 0;
        for (;;) {
            if (n == sizeof(line) - 1 || recv(fd, &line[n], 1, 0) != 1 || !line[n])
                return PAM_AUTH_ERR;
            if (line[n] == '\n') break;
            ++n;
        }
        line[n] = 0;
        if (!strcmp(line, "OK")) return PAM_SUCCESS;
        if (strncmp(line, "I ", 2) || pam_info(pamh, "%s", line + 2) != PAM_SUCCESS)
            return PAM_AUTH_ERR;
    }
    return PAM_AUTH_ERR;
}

PAM_EXTERN int pam_sm_authenticate(pam_handle_t *pamh, int flags, int argc, const char **argv)
{
    const void *service, *remote, *user, *caller;
    if ((flags & PAM_SILENT) ||
        pam_get_item(pamh, PAM_SERVICE, &service) != PAM_SUCCESS || !service ||
        pam_get_item(pamh, PAM_RHOST, &remote) != PAM_SUCCESS || (remote && *(const char *)remote) ||
        pam_get_item(pamh, PAM_USER, &user) != PAM_SUCCESS || !user)
        return PAM_AUTH_ERR;

    struct passwd pwd, *found;
    char buffer[16384];
    if (getpwnam_r(user, &pwd, buffer, sizeof(buffer), &found) || !found || !pwd.pw_uid)
        return PAM_USER_UNKNOWN;
    unsigned char kind;
    if (!argc && !strcmp(service, "kde-face") && getuid() == pwd.pw_uid && geteuid() == pwd.pw_uid)
        kind = 'K';
    else if (argc == 1 && !strcmp(argv[0], "login") && !geteuid() &&
             (!strcmp(service, "sddm") || !strcmp(service, "plasmalogin")))
        kind = 'L';
    else if (argc == 1 && !strcmp(argv[0], "sudo") && !geteuid() && !strcmp(service, "sudo") &&
             pam_get_item(pamh, PAM_RUSER, &caller) == PAM_SUCCESS && caller &&
             !strcmp(caller, user) && local_sudo(pwd.pw_uid))
        kind = 'S';
    else
        return PAM_AUTH_ERR;

    int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (fd < 0) return PAM_AUTHINFO_UNAVAIL;
    int result = verify(pamh, fd, pwd.pw_uid, kind);
    close(fd);
    return result;
}

PAM_EXTERN int pam_sm_setcred(pam_handle_t *pamh, int flags, int argc, const char **argv)
{
    (void)pamh;
    (void)flags;
    (void)argc;
    (void)argv;
    return PAM_SUCCESS;
}
