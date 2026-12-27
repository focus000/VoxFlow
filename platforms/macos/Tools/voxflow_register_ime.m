#import <Carbon/Carbon.h>
#import <Foundation/Foundation.h>
#include <stdio.h>
#include <string.h>

int main(int argc, const char *argv[]) {
    @autoreleasepool {
        BOOL dryRun = NO;
        BOOL selectActive = NO;
        NSString *explicitPath = nil;

        for (int i = 1; i < argc; i++) {
            if (strcmp(argv[i], "--dry-run") == 0) {
                dryRun = YES;
            } else if (strcmp(argv[i], "--select") == 0) {
                selectActive = YES;
            } else if (argv[i][0] != '-') {
                explicitPath = [NSString stringWithUTF8String:argv[i]];
            }
        }

        NSArray<NSString *> *candidates = explicitPath != nil
            ? @[ explicitPath ]
            : @[
                @"/Library/Input Methods/VoxFlow.app",
                [NSHomeDirectory() stringByAppendingPathComponent:@"Library/Input Methods/VoxFlow.app"]
            ];

        NSString *resolvedPath = nil;
        NSFileManager *fm = [NSFileManager defaultManager];
        for (NSString *candidate in candidates) {
            if ([fm fileExistsAtPath:candidate]) {
                resolvedPath = candidate;
                break;
            }
        }

        if (resolvedPath == nil) {
            fprintf(stderr, "voxflow-register-ime: bundle not found\n");
            return dryRun ? 0 : 1;
        }

        NSURL *bundleURL = [NSURL fileURLWithPath:resolvedPath isDirectory:YES];
        if (dryRun) {
            printf("voxflow-register-ime: verified bundle path %s\n", [resolvedPath UTF8String]);
            return 0;
        }

        OSStatus regStatus = TISRegisterInputSource((__bridge CFURLRef)bundleURL);
        if (regStatus != noErr) {
            fprintf(stderr, "voxflow-register-ime: TISRegisterInputSource returned %d\n", (int)regStatus);
        }

        NSDictionary *filter = @{
            (__bridge NSString *)kTISPropertyBundleID : @"com.voxflow.inputmethod.macos"
        };
        CFArrayRef sourceList = TISCreateInputSourceList((__bridge CFDictionaryRef)filter, true);
        if (sourceList == NULL) {
            return 0;
        }

        CFIndex count = CFArrayGetCount(sourceList);
        for (CFIndex idx = 0; idx < count; idx++) {
            TISInputSourceRef source = (TISInputSourceRef)CFArrayGetValueAtIndex(sourceList, idx);
            if (source == NULL) {
                continue;
            }
            TISEnableInputSource(source);
            if (selectActive) {
                TISSelectInputSource(source);
            }
        }
        CFRelease(sourceList);
        printf("voxflow-register-ime: registered %ld input source entries from %s\n", (long)count, [resolvedPath UTF8String]);
        return 0;
    }
}
