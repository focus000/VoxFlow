#include <CoreFoundation/CoreFoundation.h>
#include <fcntl.h>
#include <limits.h>
#include <mach-o/dyld.h>
#include <pwd.h>
#include <spawn.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

extern char **environ;

static bool file_is_executable(const char *path) {
    return path != NULL && access(path, X_OK) == 0;
}

static long parse_semantic_version_rank(const char *ver) {
    if (ver == NULL || ver[0] == '\0') {
        return 0;
    }
    if (ver[0] == 'v' || ver[0] == 'V') {
        ++ver;
    }
    unsigned int maj = 0;
    unsigned int min = 0;
    unsigned int pat = 0;
    if (sscanf(ver, "%u.%u.%u", &maj, &min, &pat) >= 2) {
        return (long)maj * 10000L + (long)min * 100L + (long)pat;
    }
    return strtol(ver, NULL, 10);
}

static CFStringRef lookup_info_plist_string(CFBundleRef bundle, const char *key_utf8) {
    if (bundle == NULL || key_utf8 == NULL) {
        return NULL;
    }
    CFStringRef key = CFStringCreateWithCStringNoCopy(
        kCFAllocatorDefault,
        key_utf8,
        kCFStringEncodingUTF8,
        kCFAllocatorNull
    );
    if (key == NULL) {
        return NULL;
    }
    CFTypeRef val = CFBundleGetValueForInfoDictionaryKey(bundle, key);
    CFRelease(key);
    if (val != NULL && CFGetTypeID(val) == CFStringGetTypeID()) {
        return (CFStringRef)val;
    }
    return NULL;
}

static long read_bundle_version_rank(const char *bundle_path) {
    if (bundle_path == NULL || bundle_path[0] == '\0') {
        return -1;
    }
    char exe_path[PATH_MAX];
    int n = snprintf(exe_path, sizeof(exe_path), "%s/Contents/MacOS/VoxFlowMac", bundle_path);
    if (n <= 0 || (size_t)n >= sizeof(exe_path) || !file_is_executable(exe_path)) {
        return -1;
    }
    CFURLRef url = CFURLCreateFromFileSystemRepresentation(
        kCFAllocatorDefault,
        (const UInt8 *)bundle_path,
        (CFIndex)strlen(bundle_path),
        true
    );
    if (url == NULL) {
        return 0;
    }
    CFBundleRef bundle = CFBundleCreate(kCFAllocatorDefault, url);
    CFRelease(url);
    if (bundle == NULL) {
        return 0;
    }

    long rank = 0;
    CFStringRef short_ver = lookup_info_plist_string(bundle, "CFBundleShortVersionString");
    if (short_ver != NULL) {
        char buf[64];
        if (CFStringGetCString(short_ver, buf, sizeof(buf), kCFStringEncodingUTF8)) {
            rank = parse_semantic_version_rank(buf);
        }
    }
    if (rank <= 0) {
        CFStringRef build_ver = lookup_info_plist_string(bundle, "CFBundleVersion");
        if (build_ver != NULL) {
            char buf[64];
            if (CFStringGetCString(build_ver, buf, sizeof(buf), kCFStringEncodingUTF8)) {
                rank = strtol(buf, NULL, 10);
            }
        }
    }
    CFRelease(bundle);
    return rank;
}

static void print_launcher_version(void) {
    char ver_buf[64] = "0.1.13";
    CFBundleRef main_bundle = CFBundleGetMainBundle();
    if (main_bundle != NULL) {
        CFStringRef short_ver = lookup_info_plist_string(main_bundle, "CFBundleShortVersionString");
        if (short_ver != NULL) {
            (void)CFStringGetCString(short_ver, ver_buf, sizeof(ver_buf), kCFStringEncodingUTF8);
        }
    }
    if (ver_buf[0] == 'v' || ver_buf[0] == 'V') {
        printf("VoxFlowLauncher %s\n", ver_buf);
    } else {
        printf("VoxFlowLauncher v%s\n", ver_buf);
    }
}

static void post_open_welcome_notification(void) {
    CFNotificationCenterRef center = CFNotificationCenterGetDistributedCenter();
    if (center == NULL) {
        return;
    }
    CFStringRef name = CFStringCreateWithCString(
        kCFAllocatorDefault,
        "com.voxflow.macos.openWelcome",
        kCFStringEncodingUTF8
    );
    if (name != NULL) {
        CFNotificationCenterPostNotification(center, name, NULL, NULL, true);
        CFRelease(name);
    }
}

static void spawn_detached_ime_daemon(const char *ime_bundle_path) {
    char exe_path[PATH_MAX];
    int n = snprintf(exe_path, sizeof(exe_path), "%s/Contents/MacOS/VoxFlowMac", ime_bundle_path);
    if (n <= 0 || (size_t)n >= sizeof(exe_path) || !file_is_executable(exe_path)) {
        return;
    }

    posix_spawn_file_actions_t actions;
    posix_spawnattr_t attr;
    if (posix_spawn_file_actions_init(&actions) != 0) {
        return;
    }
    if (posix_spawnattr_init(&attr) != 0) {
        posix_spawn_file_actions_destroy(&actions);
        return;
    }

    (void)posix_spawn_file_actions_addopen(&actions, STDIN_FILENO, "/dev/null", O_RDONLY, 0);
    (void)posix_spawn_file_actions_addopen(&actions, STDOUT_FILENO, "/dev/null", O_WRONLY, 0);
    (void)posix_spawn_file_actions_addopen(&actions, STDERR_FILENO, "/dev/null", O_WRONLY, 0);
    (void)posix_spawnattr_setflags(&attr, POSIX_SPAWN_SETPGROUP);
    (void)posix_spawnattr_setpgroup(&attr, 0);

    char arg0[] = "VoxFlowMac";
    char arg1[] = "--open-welcome";
    char *spawn_argv[] = { arg0, arg1, NULL };
    pid_t child_pid = 0;
    (void)posix_spawn(&child_pid, exe_path, &actions, &attr, spawn_argv, environ);

    posix_spawnattr_destroy(&attr);
    posix_spawn_file_actions_destroy(&actions);
}

int main(int argc, const char *argv[]) {
    for (int i = 1; i < argc; ++i) {
        if (strcmp(argv[i], "--dry-run") == 0) {
            puts("VoxFlowLauncher: ready (notification=com.voxflow.macos.openWelcome)");
            return 0;
        }
        if (strcmp(argv[i], "--version") == 0 || strcmp(argv[i], "-V") == 0) {
            print_launcher_version();
            return 0;
        }
    }

    const char *home = getenv("HOME");
    if (home == NULL || home[0] == '\0') {
        struct passwd *pw = getpwuid(getuid());
        if (pw != NULL) {
            home = pw->pw_dir;
        }
    }

    bool prefer_user_domain = false;
    char self_raw[PATH_MAX];
    uint32_t self_len = (uint32_t)sizeof(self_raw);
    if (home != NULL && home[0] != '\0' && _NSGetExecutablePath(self_raw, &self_len) == 0) {
        char self_real[PATH_MAX];
        const char *self_check = realpath(self_raw, self_real) != NULL ? self_real : self_raw;
        size_t home_len = strlen(home);
        if (strncmp(self_check, home, home_len) == 0 &&
            (self_check[home_len] == '/' || self_check[home_len] == '\0')) {
            prefer_user_domain = true;
        }
    }

    const char *system_bundle = "/Library/Input Methods/VoxFlow.app";
    char user_bundle[PATH_MAX];
    user_bundle[0] = '\0';
    if (home != NULL && home[0] != '\0') {
        (void)snprintf(user_bundle, sizeof(user_bundle), "%s/Library/Input Methods/VoxFlow.app", home);
    }

    long sys_rank = read_bundle_version_rank(system_bundle);
    long usr_rank = user_bundle[0] != '\0' ? read_bundle_version_rank(user_bundle) : -1;

    const char *resolved_bundle = NULL;
    if (sys_rank >= 0 && usr_rank >= 0) {
        if (usr_rank > sys_rank) {
            resolved_bundle = user_bundle;
        } else if (sys_rank > usr_rank) {
            resolved_bundle = system_bundle;
        } else {
            resolved_bundle = prefer_user_domain ? user_bundle : system_bundle;
        }
    } else if (usr_rank >= 0) {
        resolved_bundle = user_bundle;
    } else if (sys_rank >= 0) {
        resolved_bundle = system_bundle;
    }

    post_open_welcome_notification();
    if (resolved_bundle != NULL) {
        spawn_detached_ime_daemon(resolved_bundle);
    }
    return 0;
}
