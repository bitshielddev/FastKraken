#import <AppKit/AppKit.h>
#import <UserNotifications/UserNotifications.h>
#import <dispatch/dispatch.h>
#include <stdbool.h>

static NSString *const identifier = @"dev.fastkraken.gitclient.overview.checks";

// Accessed on the main thread. Invalidates an in-flight permission lookup when
// the Overview closes, the app activates, or the preference is switched off.
static NSUInteger generation;

bool fastkraken_check_alerts_available(void) {
    NSBundle *bundle = NSBundle.mainBundle;
    return [bundle.bundleIdentifier isEqualToString:@"dev.fastkraken.gitclient"] &&
           [bundle.bundleURL.pathExtension isEqualToString:@"app"];
}

void fastkraken_request_check_alerts(void) {
    [UNUserNotificationCenter.currentNotificationCenter requestAuthorizationWithOptions:UNAuthorizationOptionAlert
                                                                       completionHandler:^(BOOL granted, NSError *error) {
        (void)granted;
        (void)error;
    }];
}

void fastkraken_clear_check_alerts(void) {
    if (generation == 0) {
        return;
    }
    generation += 1;
    [UNUserNotificationCenter.currentNotificationCenter removePendingNotificationRequestsWithIdentifiers:@[identifier]];
}

void fastkraken_post_check_alert(const char *title, const char *body) {
    if (NSApp.isActive) {
        return;
    }
    UNMutableNotificationContent *content = [[UNMutableNotificationContent alloc] init];
    content.title = [NSString stringWithUTF8String:title];
    content.body = [NSString stringWithUTF8String:body];
    NSUInteger posting = ++generation;
    UNUserNotificationCenter *center = UNUserNotificationCenter.currentNotificationCenter;
    [center getNotificationSettingsWithCompletionHandler:^(UNNotificationSettings *settings) {
        if (settings.authorizationStatus != UNAuthorizationStatusAuthorized ||
            settings.alertSetting != UNNotificationSettingEnabled) {
            return;
        }
        dispatch_async(dispatch_get_main_queue(), ^{
            if (posting != generation || NSApp.isActive) {
                return;
            }
            UNTimeIntervalNotificationTrigger *trigger = [UNTimeIntervalNotificationTrigger triggerWithTimeInterval:1 repeats:NO];
            UNNotificationRequest *request = [UNNotificationRequest requestWithIdentifier:identifier content:content trigger:trigger];
            [center addNotificationRequest:request withCompletionHandler:nil];
        });
    }];
}
