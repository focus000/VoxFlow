#include <CoreFoundation/CoreFoundation.h>
#include <pwd.h>
#include <spawn.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

extern char **environ;

static bool bundle_exists(const char *path) {
    struct stat st;
    return path != NULL && stat(path, &st) == 0 && S_ISDIR(st.st_mode);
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

int main(int argc, const char *argv[]) {
    for (int i = 1; i < argc; ++i) {
        if (strcmp(argv[i], "--dry-run") == 0) {
            puts("VoxFlowLauncher: ready (notification=com.voxflow.macos.openWelcome)");
            return 0;
        }
    }

    const char *system_bundle = "/Library/Input Methods/VoxFlow.app";
    char resolved_bundle[1024];
    resolved_bundle[0] = '\0';

    if (bundle_exists(system_bundle)) {
        snprintf(resolved_bundle, sizeof(resolved_bundle), "%s", system_bundle);
    } else {
        const char *home = getenv("HOME");
        if (home == NULL || home[0] == '\0') {
            struct passwd *pw = getpwuid(getuid());
            if (pw != NULL) {
                home = pw->pw_dir;
            }
        }
        if (home != NULL && home[0] != '\0') {
            char candidate[1024];
            snprintf(candidate, sizeof(candidate), "%s/Library/Input Methods/VoxFlow.app", home);
            if (bundle_exists(candidate)) {
                snprintf(resolved_bundle, sizeof(resolved_bundle), "%s", candidate);
            }
        }
    }

    post_open_welcome_notification();

    if (resolved_bundle[0] != '\0') {
        char cmd_open[] = "/usr/bin/open";
        char flag_a[] = "-a";
        char flag_args[] = "--args";
        char flag_welcome[] = "--open-welcome";
        char *open_argv[] = {
            cmd_open,
            flag_a,
            resolved_bundle,
            flag_args,
            flag_welcome,
            NULL
        };
        pid_t child_pid = 0;
        if (posix_spawn(&child_pid, cmd_open, NULL, NULL, open_argv, environ) == 0) {
            int status = 0;
            (void)waitpid(child_pid, &status, 0);
        }
        post_open_welcome_notification();
    }

    return 0;
}
