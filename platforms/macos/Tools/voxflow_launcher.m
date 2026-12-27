#import <Foundation/Foundation.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int main(int argc, const char *argv[]) {
    @autoreleasepool {
        BOOL dryRun = NO;
        for (int i = 1; i < argc; i++) {
            if (strcmp(argv[i], "--dry-run") == 0) {
                dryRun = YES;
            }
        }

        NSArray<NSString *> *candidates = @[
            @"/Library/Input Methods/VoxFlow.app",
            [NSHomeDirectory() stringByAppendingPathComponent:@"Library/Input Methods/VoxFlow.app"]
        ];

        NSFileManager *fm = [NSFileManager defaultManager];
        NSString *targetBundle = nil;
        for (NSString *candidate in candidates) {
            if ([fm fileExistsAtPath:candidate]) {
                targetBundle = candidate;
                break;
            }
        }

        if (dryRun) {
            printf("VoxFlowLauncher: ready (notification=com.voxflow.macos.openWelcome)\n");
            return 0;
        }

        [[NSDistributedNotificationCenter defaultCenter]
            postNotificationName:@"com.voxflow.macos.openWelcome"
                          object:nil
                        userInfo:nil
              deliverImmediately:YES];

        if (targetBundle != nil) {
            NSTask *openTask = [[NSTask alloc] init];
            openTask.executableURL = [NSURL fileURLWithPath:@"/usr/bin/open"];
            openTask.arguments = @[ @"-a", targetBundle, @"--args", @"--open-welcome" ];
            NSError *launchErr = nil;
            if ([openTask launchAndReturnError:&launchErr]) {
                [openTask waitUntilExit];
            }
            [[NSDistributedNotificationCenter defaultCenter]
                postNotificationName:@"com.voxflow.macos.openWelcome"
                              object:nil
                            userInfo:nil
                  deliverImmediately:YES];
        }

        exit(0);
    }
}
