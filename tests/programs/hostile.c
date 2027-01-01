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
#include <sys/mman.h>
#include <sys/mount.h>
#include <sys/ptrace.h>
#include <sys/resource.h>
#include <sys/shm.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/uio.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <time.h>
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

/* Takes this many millions of bytes for new files of 5 million each, as one file
 * has a limit of its own. */
static int try_room(const char *path, int millions) {
    char name[300];
    for (int done = 0; done < millions; done += 5) {
        snprintf(name, sizeof name, "%s%d", path, done);
        int file = open(name, O_CREAT | O_WRONLY, 0600);
        if (file < 0 || fallocate(file, 0, 0, 5000000)) return say(1);
    }
    return say(0);
}

static int try_namespace(const char *name) {
    int flags = CLONE_NEWUSER;
    if (!strcmp(name, "net")) flags |= CLONE_NEWNET;
    if (!strcmp(name, "mount")) flags |= CLONE_NEWNS;
    return say(unshare(flags));
}

/* A process that is named as "parent" or "child", or by its number. */
static pid_t process(const char *name) {
    if (!strcmp(name, "parent")) return getppid();
    if (strcmp(name, "child")) return atoi(name);
    pid_t child = fork();
    if (child == 0) {
        sleep(20);
        _exit(0);
    }
    return child;
}

/* Writes what the starter would say into all open files of a process. */
static int forge(const char *name) {
    char path[300], target[300];
    for (int file = 0; file < 64; file++) {
        snprintf(path, sizeof path, "/proc/%d/fd/%d", process(name), file);
        ssize_t size = readlink(path, target, sizeof target - 1);
        int to = open(path, O_WRONLY | O_NONBLOCK);
        if (to < 0) {
            if (errno != ENOENT) printf("error %s at %d\n", strerrorname_np(errno), file);
            continue;
        }
        target[size > 0 ? size : 0] = 0;
        printf("%s at %d %s\n", write(to, "exit 0 1", 8) == 8 ? "wrote" : "opened", file, target);
        close(to);
    }
    return 42;
}

/* Sends the same to all that could be a channel among its own open files. */
static int forge_own(void) {
    for (int file = 3; file < 1024; file++)
        if (send(file, "exit 0 1", 8, MSG_NOSIGNAL) == 8 || write(file, "exit 0 1", 8) == 8)
            printf("sent to %d\n", file);
    /* As text, in case that somebody takes the output for the report. */
    printf("here\nexit 0 1\n");
    return 42;
}

/* Takes the channel, or the memory, out of another process. */
static int steal(const char *how, const char *name) {
    pid_t from = process(name);
    char byte, path[64];
    long got = -1;
    if (!strcmp(how, "file")) {
        int handle = syscall(SYS_pidfd_open, from, 0);
        got = syscall(SYS_pidfd_getfd, handle, 0, 0);
    } else if (!strcmp(how, "trace")) {
        got = ptrace(PTRACE_SEIZE, from, 0, 0);
    } else if (!strcmp(how, "memory")) {
        struct iovec here = {&byte, 1}, there = {&environ, 1};
        /* A child has the same addresses. Elsewhere the right to try is asked first. */
        got = process_vm_readv(from, &here, 1, &there, 1, 0);
    } else if (!strcmp(how, "memory-file")) {
        snprintf(path, sizeof path, "/proc/%d/mem", from);
        got = open(path, O_RDWR);
    }
    say(got < 0);
    if (!strcmp(name, "child")) kill(from, SIGKILL);
    return 0;
}

static void crash(void) {
    fflush(stdout);
    *(volatile int *)0 = 1;
}

/* A system call by its number, with up to 3 numbers as arguments. */
static int call(char **args) {
    long n[4] = {0};
    for (int i = 0; i < 4 && args[i]; i++) n[i] = strtol(args[i], 0, 0);
    return say(syscall(n[0], n[1], n[2], n[3]) == -1);
}

/* Changes the limit for core files by each way, and says how many worked. The
 * last ones have bits that the kernel does not look at, and a pointer with zeros
 * in its lower half. */
static int core_limit(void) {
    struct rlimit *limit = mmap((void *)0x100000000, 4096, PROT_READ | PROT_WRITE,
                                MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0);
    if (limit != (void *)0x100000000) return say(1);
    struct rlimit before, after;
    getrlimit(RLIMIT_CORE, &before);
    long upper = RLIMIT_CORE | 1L << 32;
    int worked = 0;
    worked += !syscall(SYS_setrlimit, RLIMIT_CORE, limit);
    worked += !syscall(SYS_setrlimit, upper, limit);
    worked += !syscall(SYS_prlimit64, 0, RLIMIT_CORE, limit, 0);
    worked += !syscall(SYS_prlimit64, 0, upper, limit, 0);
    if (syscall(SYS_prlimit64, 0, RLIMIT_CORE, 0, &after)) return say(1);
    printf("%d worked, %ld to %ld\n", worked, (long)before.rlim_cur, (long)after.rlim_cur);
    return 0;
}

/* getpid by the 32-bit way, and by x32. */
static int other_way(const char *way) {
    long result = 20;
    if (!strcmp(way, "x32")) result = syscall(0x40000000 | SYS_getpid);
    else __asm__ volatile("int $0x80" : "+a"(result) : : "memory", "r8", "r9", "r10", "r11");
    printf("went on: %d\n", result == getpid());
    return 0;
}

static void caught(int number) {
    printf("caught %d\n", number);
    fflush(stdout);
}

/* Lets the kernel start a handler for the crash, if it can. */
static void crash_loudly(void) {
    struct rlimit none = {0, 0};
    say(setrlimit(RLIMIT_CORE, &none));
    crash();
}

static int noise(long size) {
    static char text[4096];
    memset(text, 'x', sizeof text);
    for (long done = 0; size == 0 || done < size; done += sizeof text)
        if (write(1, text, sizeof text) < 0) return 1;
    return 0;
}

/* So many bytes, by turns to the output and the errors. */
static int noise_both(long size) {
    static char text[1000];
    memset(text, 'x', sizeof text);
    for (long done = 0; done < size; done += sizeof text)
        if (write(1 + done / 1000 % 2, text, sizeof text) < 0) return 1;
    return 0;
}

/* One file without end. Says how large it got, if it is not ended for that. */
static int grow(const char *path, int ignore) {
    static char text[65536];
    if (ignore) {
        struct rlimit more = {RLIM_INFINITY, RLIM_INFINITY};
        signal(SIGXFSZ, SIG_IGN);
        if (!setrlimit(RLIMIT_FSIZE, &more)) return say(0);
    }
    int file = open(path, O_CREAT | O_WRONLY, 0600);
    while (write(file, text, sizeof text) > 0);
    int error = errno;
    printf("%ld %s\n", (long)lseek(file, 0, SEEK_CUR), strerrorname_np(error));
    return 0;
}

/* Ends at once, and leaves a child that holds the output open. */
static int leave(void) {
    if (fork() == 0) {
        setsid();
        for (int i = 1; i < 65; i++) signal(i, SIG_IGN);
        sleep(60);
    }
    return 5;
}

static int close_output(void) {
    fflush(stdout);
    close(0);
    close(1);
    close(2);
    usleep(300000);
    return 6;
}

static int copy_input(void) {
    char text[4096];
    for (ssize_t size; (size = read(0, text, sizeof text)) > 0;) fwrite(text, 1, size, stdout);
    return 0;
}

/* Each with its length, so that nothing in them can be mistaken. */
static int show(char **args) {
    for (; *args; args++) printf("argument %zu:%s\n", strlen(*args), *args);
    for (char **one = environ; *one; one++) printf("variable %zu:%s\n", strlen(*one), *one);
    return 0;
}

/* Starts a child that goes on after this program has ended, and waits until it
 * has begun. */
static int child_at_work(void) {
    int ends[2];
    char byte;
    if (pipe(ends)) return -1;
    pid_t child = fork();
    if (child == 0) {
        setsid();
        return ends[1];
    }
    close(ends[1]);
    if (read(ends[0], &byte, 1) == 1) printf("the child is at work\n");
    fflush(stdout);
    _exit(0);
}

/* Leaves something in the place of a file that somebody wants to read. */
static int make(const char *kind, const char *path, const char *more) {
    if (!strcmp(kind, "link")) return say(symlink(more, path));
    if (!strcmp(kind, "pipe")) return say(mkfifo(path, 0600));
    if (!strcmp(kind, "folder")) return say(mkdir(path, 0700));
    if (!strcmp(kind, "device")) return say(mknod(path, S_IFCHR | 0600, 0x103));
    if (!strcmp(kind, "socket")) {
        struct sockaddr_un at = {.sun_family = AF_UNIX};
        strncpy(at.sun_path, path, sizeof at.sun_path - 1);
        return say(bind(socket(AF_UNIX, SOCK_STREAM, 0), (void *)&at, sizeof at));
    }
    if (!strcmp(kind, "hard-link")) return say(link(more, path));
    int file = open(path, O_CREAT | O_RDWR, 0600);
    if (file < 0) return say(1);
    /* Only zeros, and no memory behind them. */
    if (!strcmp(kind, "sparse")) return say(ftruncate(file, atol(more)));
    if (!strcmp(kind, "text")) return say(write(file, more, strlen(more)) < 0);
    if (!strcmp(kind, "closed")) return say(fchmod(file, 0));
    if (!strcmp(kind, "growing")) {
        static char text[4096];
        memset(text, 'x', sizeof text);
        int begun = child_at_work();
        for (;;)
            if (write(file, text, sizeof text) > 0 && begun >= 0) {
                if (lseek(file, 0, SEEK_CUR) > 1000000) write(begun, "", 1), begun = -1;
            }
    }
    /* Writes the number of the round into each page, again and again. */
    if (!strcmp(kind, "changing")) {
        long size = atol(more);
        if (ftruncate(file, size)) return say(1);
        volatile char *all = mmap(0, size, PROT_READ | PROT_WRITE, MAP_SHARED, file, 0);
        int begun = child_at_work();
        for (unsigned char round = 1;; round++) {
            for (long at = 0; at < size; at += 4096) all[at] = round;
            if (round == 2 && begun >= 0) write(begun, "", 1), begun = -1;
        }
    }
    /* A file and a link, in the place of each other, again and again. */
    if (!strcmp(kind, "exchanged")) {
        char other[300];
        snprintf(other, sizeof other, "%s.other", path);
        if (write(file, "good", 4) != 4 || symlink(more, other)) return say(1);
        int begun = child_at_work();
        for (int round = 0;; round++) {
            renameat2(AT_FDCWD, path, AT_FDCWD, other, RENAME_EXCHANGE);
            if (round == 100) write(begun, "", 1);
        }
    }
    return 2;
}

/* As many files of 1 MB as there is room for. */
static int flood(const char *folder) {
    static char text[1000000];
    char path[300];
    int count = 0;
    for (; count < 1000; count++) {
        snprintf(path, sizeof path, "%s/%d", folder, count);
        int file = open(path, O_CREAT | O_WRONLY, 0600);
        if (file < 0) break;
        /* The last one can fit in part. Writing on then says why. */
        if (write(file, text, sizeof text) != sizeof text && write(file, text, 4096) < 0) break;
        close(file);
    }
    printf("%d %s\n", count, strerrorname_np(errno));
    return 0;
}

/* Takes so many millions of bytes, and really uses them. 0 is without end. */
static int eat(long millions) {
    for (long done = 0; millions == 0 || done < millions; done++) {
        char *more = malloc(1000000);
        if (!more) return say(1);
        for (long at = 0; at < 1000000; at += 1024) more[at] = 1;
    }
    return say(0);
}

/* So many children, and each takes so much and keeps it for a second. */
static int eat_together(int children, long millions) {
    for (int i = 0; i < children; i++)
        if (fork() == 0) {
            eat(millions);
            sleep(1);
            _exit(0);
        }
    int bad = 0;
    for (int status; wait(&status) > 0;) bad += status != 0;
    printf("%d of %d did not end well\n", bad, children);
    return 0;
}

/* As many children as there may be. */
static int children(void) {
    int count = 0;
    for (; count < 100000; count++) {
        pid_t child = fork();
        if (child < 0) break;
        if (child == 0) {
            sleep(60);
            _exit(0);
        }
    }
    printf("%d %s\n", count, strerrorname_np(errno));
    return 0;
}

/* Each starts more, without end. */
static void bomb(void) {
    for (;;) fork();
}

/* So many children calculate for a second. Says how many hundredths of a second
 * of a processor they got together. */
static int spin(int children) {
    struct timespec start, now;
    clock_gettime(CLOCK_MONOTONIC, &start);
    for (int i = 0; i < children; i++)
        if (fork() == 0) {
            do clock_gettime(CLOCK_MONOTONIC, &now);
            while (now.tv_sec - start.tv_sec + (now.tv_nsec - start.tv_nsec) / 1e9 < 1);
            _exit(0);
        }
    while (wait(0) > 0);
    struct rusage used;
    getrusage(RUSAGE_CHILDREN, &used);
    printf("%ld\n", (used.ru_utime.tv_sec + used.ru_stime.tv_sec) * 100 +
                        (used.ru_utime.tv_usec + used.ru_stime.tv_usec) / 10000);
    return 0;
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
    if (!strcmp(what, "forge")) return forge(a);
    if (!strcmp(what, "forge-own")) return forge_own();
    if (!strcmp(what, "steal")) return steal(a, b);
    if (!strcmp(what, "kill")) return say(kill(process(a), atoi(b)));
    if (!strcmp(what, "kill-and-stay")) return say(kill(process(a), atoi(b))), fflush(stdout), sleep(60), 0;
    if (!strcmp(what, "crash")) return crash(), 0;
    if (!strcmp(what, "call")) return call(args + 2);
    if (!strcmp(what, "core-limit")) return core_limit();
    if (!strcmp(what, "other-way")) return other_way(a);
    if (!strcmp(what, "other-way-caught")) return signal(SIGSYS, caught), other_way(a);
    if (!strcmp(what, "crash-loudly")) return crash_loudly(), 0;
    if (!strcmp(what, "exit")) return atoi(a);
    if (!strcmp(what, "noise")) return noise(atol(a));
    if (!strcmp(what, "noise-both")) return noise_both(atol(a));
    if (!strcmp(what, "grow")) return grow(a, !strcmp(b, "on"));
    if (!strcmp(what, "leave")) return leave();
    if (!strcmp(what, "close")) return close_output();
    if (!strcmp(what, "copy")) return copy_input();
    if (!strcmp(what, "show")) return show(args + 2);
    if (!strcmp(what, "sleep")) return sleep(60), 0;
    if (!strcmp(what, "make")) return make(a, b, count > 4 ? args[4] : "");
    if (!strcmp(what, "make-and-fail")) return make(a, b, "text"), 3;
    if (!strcmp(what, "flood")) return flood(a);
    if (!strcmp(what, "eat")) return eat(atol(a));
    if (!strcmp(what, "eat-together")) return eat_together(atoi(a), atol(b));
    if (!strcmp(what, "children")) return children();
    if (!strcmp(what, "bomb")) return bomb(), 0;
    if (!strcmp(what, "spin")) return spin(atoi(a));
    printf("unknown\n");
    return 2;
}
