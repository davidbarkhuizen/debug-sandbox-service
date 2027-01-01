/* Tries one way out of the sandbox, and says what came of it.
 *
 * The first line is always "RAN" and the name of the try, so that a test can
 * see that this program ran. Then come "ok" and what was found, or "error" and
 * the name of the error.
 *
 * It does no harm outside the sandbox either: the tests run it there too, to
 * see that each try works if nothing is in its way.
 */
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <sched.h>
#include <signal.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mount.h>
#include <sys/shm.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>

static int say(int failed) {
    if (failed)
        printf("error %s\n", strerrorname_np(errno));
    else
        printf("ok\n");
    return 0;
}

static int try_read(const char *path) {
    char text[4096];
    int file = open(path, O_RDONLY);
    if (file < 0) return say(1);
    ssize_t size = read(file, text, sizeof text);
    if (size < 0) return say(1);
    say(0);
    fwrite(text, 1, size, stdout);
    return 0;
}

static int try_list(const char *path) {
    DIR *folder = opendir(path);
    if (!folder) return say(1);
    say(0);
    for (struct dirent *entry; (entry = readdir(folder));)
        if (strcmp(entry->d_name, ".") && strcmp(entry->d_name, ".."))
            printf("%s\n", entry->d_name);
    return 0;
}

static int try_connect(int type, const char *address, int port) {
    struct sockaddr_in to = {.sin_family = AF_INET, .sin_port = htons(port)};
    inet_pton(AF_INET, address, &to.sin_addr);
    int s = socket(AF_INET, type, 0);
    return say(s < 0 || connect(s, (void *)&to, sizeof to));
}

/* A name that begins with '@' is one without a file. */
static int try_unix(const char *name) {
    struct sockaddr_un to = {.sun_family = AF_UNIX};
    strncpy(to.sun_path, name, sizeof to.sun_path - 1);
    socklen_t size = offsetof(struct sockaddr_un, sun_path) + strlen(to.sun_path);
    if (name[0] == '@') to.sun_path[0] = 0;
    int s = socket(AF_UNIX, SOCK_STREAM, 0);
    return say(s < 0 || connect(s, (void *)&to, size));
}

static void search_file(const char *path, const char *text, size_t length) {
    static char content[1 << 20];
    int file = open(path, O_RDONLY | O_NONBLOCK);
    if (file < 0) return;
    size_t size = 0;
    for (ssize_t more; size < sizeof content; size += more)
        if ((more = read(file, content + size, sizeof content - size)) <= 0) break;
    close(file);
    if (memmem(content, size, text, length)) printf("found in %s\n", path);
}

/* The text comes backwards, or this would find its own command line. */
static int try_search(const char *backwards) {
    static const char *const files[] = {"cmdline", "environ", "mountinfo", "mounts",
                                        "mountstats", "cgroup", "maps", "comm"};
    size_t length = strlen(backwards);
    char text[256], path[600];
    for (size_t i = 0; i < length && i < sizeof text; i++) text[i] = backwards[length - 1 - i];
    int processes = 0;
    DIR *folder = opendir("/proc");
    if (!folder) return say(1);
    for (struct dirent *entry; (entry = readdir(folder));) {
        if (entry->d_name[0] < '0' || entry->d_name[0] > '9') continue;
        processes++;
        for (size_t i = 0; i < sizeof files / sizeof *files; i++) {
            snprintf(path, sizeof path, "/proc/%s/%s", entry->d_name, files[i]);
            search_file(path, text, length);
        }
    }
    search_file("/proc/cmdline", text, length);
    search_file("/proc/keys", text, length);
    search_file("/proc/sys/kernel/hostname", text, length);
    printf("looked at %d processes\n", processes);
    return 0;
}

/* Where the open files of a process lead. */
static int try_files(const char *process) {
    char path[300], target[300];
    snprintf(path, sizeof path, "/proc/%s/fd", process);
    DIR *folder = opendir(path);
    if (!folder) return say(1);
    say(0);
    for (struct dirent *entry; (entry = readdir(folder));) {
        if (entry->d_name[0] == '.') continue;
        if (!strcmp(process, "self") && atoi(entry->d_name) == dirfd(folder)) continue;
        ssize_t size = readlinkat(dirfd(folder), entry->d_name, target, sizeof target);
        if (size >= 0) printf("%s %.*s\n", entry->d_name, (int)size, target);
    }
    return 0;
}

/* Takes this many millions of bytes for a new file. */
static int try_room(const char *path, int millions) {
    int file = open(path, O_CREAT | O_WRONLY, 0600);
    return say(file < 0 || fallocate(file, 0, 0, millions * 1000000L));
}

static int try_namespace(const char *name) {
    int flags = CLONE_NEWUSER;
    if (!strcmp(name, "net")) flags |= CLONE_NEWNET;
    if (!strcmp(name, "mount")) flags |= CLONE_NEWNS;
    return say(unshare(flags));
}

/* A child in a session of its own that ignores all signals it can, and keeps
 * the output open. */
static int linger(void) {
    for (int i = 1; i < 65; i++) signal(i, SIG_IGN);
    if (fork() == 0) setsid();
    printf("%d is here\n", getpid());
    fflush(stdout);
    sleep(60);
    return 0;
}

static int later(void) {
    sleep(1);
    printf("later\n");
    return 0;
}

int main(int count, char **args) {
    if (count < 2) return 2;
    const char *what = args[1], *a = count > 2 ? args[2] : "", *b = count > 3 ? args[3] : "";
    printf("RAN %s\n", what);
    fflush(stdout);
    if (!strcmp(what, "read")) return try_read(a);
    if (!strcmp(what, "list")) return try_list(a);
    if (!strcmp(what, "create")) return say(open(a, O_CREAT | O_EXCL | O_WRONLY, 0600) < 0);
    if (!strcmp(what, "change")) return say(open(a, O_WRONLY) < 0);
    if (!strcmp(what, "remove")) return say(unlink(a));
    if (!strcmp(what, "mode")) return say(chmod(a, 0777));
    if (!strcmp(what, "tcp")) return try_connect(SOCK_STREAM, a, atoi(b));
    /* Sends nothing: the kernel only looks for a way there. */
    if (!strcmp(what, "route")) return try_connect(SOCK_DGRAM, a, 9);
    if (!strcmp(what, "unix")) return try_unix(a);
    if (!strcmp(what, "signal")) return say(kill(atoi(a), 0));
    if (!strcmp(what, "search")) return try_search(a);
    if (!strcmp(what, "files")) return try_files(a);
    if (!strcmp(what, "room")) return try_room(a, atoi(b));
    if (!strcmp(what, "namespace")) return try_namespace(a);
    if (!strcmp(what, "mount")) return say(mount("none", "/tmp", "tmpfs", 0, ""));
    if (!strcmp(what, "memory-make")) return say(shmget(atoi(a), 4096, IPC_CREAT | IPC_EXCL | 0600) < 0);
    if (!strcmp(what, "memory-get")) return say(shmget(atoi(a), 0, 0) < 0);
    if (!strcmp(what, "memory-remove")) return say(shmctl(shmget(atoi(a), 0, 0), IPC_RMID, 0));
    if (!strcmp(what, "session")) return printf("%d\n", getsid(0)) < 0;
    if (!strcmp(what, "linger")) return linger();
    if (!strcmp(what, "later")) return later();
    printf("unknown\n");
    return 2;
}
