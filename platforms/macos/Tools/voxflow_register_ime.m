#import <Carbon/Carbon.h>
#import <Foundation/Foundation.h>
#include <stdio.h>
#include <string.h>

static NSInteger vfVersionRankForBundleAtPath(NSString *path) {
    NSBundle *bundle = [NSBundle bundleWithPath:path];
    if (bundle == nil) {
        return -1;
    }
    NSString *shortVer = [bundle objectForInfoDictionaryKey:@"CFBundleShortVersionString"];
    if ([shortVer isKindOfClass:[NSString class]] && shortVer.length > 0) {
        NSString *clean = [shortVer hasPrefix:@"v"] ? [shortVer substringFromIndex:1] : shortVer;
        NSArray<NSString *> *parts = [[clean componentsSeparatedByString:@"-"][0] componentsSeparatedByString:@"."];
        if (parts.count >= 2) {
            NSInteger maj = parts[0].integerValue;
            NSInteger min = parts[1].integerValue;
            NSInteger pat = parts.count >= 3 ? parts[2].integerValue : 0;
            return maj * 10000 + min * 100 + pat;
        }
    }
    NSString *buildVer = [bundle objectForInfoDictionaryKey:@"CFBundleVersion"];
    if ([buildVer isKindOfClass:[NSString class]] && buildVer.length > 0) {
        return buildVer.integerValue;
    }
    return 0;
}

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

        NSFileManager *fm = [NSFileManager defaultManager];
        NSString *resolvedPath = nil;
        if (explicitPath != nil) {
            if ([fm fileExistsAtPath:explicitPath]) {
                resolvedPath = explicitPath;
            }
        } else {
            NSArray<NSString *> *candidates = @[
                @"/Library/Input Methods/VoxFlow.app",
                [NSHomeDirectory() stringByAppendingPathComponent:@"Library/Input Methods/VoxFlow.app"]
            ];
            NSInteger bestRank = -1;
            for (NSString *candidate in candidates) {
                if ([fm fileExistsAtPath:candidate]) {
                    NSInteger rank = vfVersionRankForBundleAtPath(candidate);
                    if (rank > bestRank) {
                        bestRank = rank;
                        resolvedPath = candidate;
                    }
                }
            }
        }

        if (resolvedPath == nil) {
            fprintf(stderr, "voxflow-register-ime: bundle not found\n");
            return dryRun ? 0 : 1;
        }

        NSURL *bundleURL = [[NSURL fileURLWithPath:resolvedPath isDirectory:YES] URLByStandardizingPath];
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

        NSString *canonicalBundlePath = bundleURL.path;
        CFIndex count = CFArrayGetCount(sourceList);
        NSInteger enabledCount = 0;
        for (CFIndex idx = 0; idx < count; idx++) {
            TISInputSourceRef source = (TISInputSourceRef)CFArrayGetValueAtIndex(sourceList, idx);
            if (source == NULL) {
                continue;
            }
            NSURL *iconURL = (__bridge NSURL *)TISGetInputSourceProperty(source, kTISPropertyIconImageURL);
            NSString *iconPath = iconURL.URLByStandardizingPath.path;
            if (iconPath != nil && ![iconPath hasPrefix:canonicalBundlePath]) {
                TISDeselectInputSource(source);
                TISDisableInputSource(source);
                continue;
            }
            TISEnableInputSource(source);
            enabledCount++;
            if (selectActive) {
                TISSelectInputSource(source);
            }
        }
        CFRelease(sourceList);
        printf("voxflow-register-ime: registered %ld input source entries from %s\n", (long)enabledCount, [resolvedPath UTF8String]);
        return 0;
    }
}
