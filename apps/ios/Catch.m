#import "Bridging.h"
#import <XCTest/XCTest.h>

@interface XCUIDevice (HiveAutomation)
- (BOOL)enableAutomationMode:(NSError **)error;
@end

BOOL HiveEnableAutomation(void) {
  @try {
    XCUIDevice *d = XCUIDevice.sharedDevice;
    if (![d respondsToSelector:@selector(enableAutomationMode:)]) return NO;
    NSError *err = nil;
    return [d enableAutomationMode:&err];
  } @catch (NSException *e) { return NO; }
}

id HiveTry(id (NS_NOESCAPE ^block)(void), NSString **error) {
  @try { return block(); }
  @catch (NSException *e) { if (error) *error = e.reason ?: e.name; return nil; }
}
