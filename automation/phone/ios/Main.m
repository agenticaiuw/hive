// Hive iOS Launcher + DDI mount: brings up HiveApp immediately, mounts DDI over loopback VPN, then dlopens XCTest.
#import <UIKit/UIKit.h>
#import <HiveApp/HiveApp-Swift.h>
#import <TargetConditionals.h>
#import <CoreFoundation/CoreFoundation.h>
#import <dlfcn.h>

#if !TARGET_OS_SIMULATOR
#import <NetworkExtension/NetworkExtension.h>
#import <dns_sd.h>
#import <sys/select.h>
#import <arpa/inet.h>

extern int hive_mount_ddi(uint16_t, const char *, const char *, bool);
extern int hive_pair_on_device(const char *identity, char *device, size_t capacity);
extern void hive_cancel_pair_on_device(void);

typedef struct { DNSServiceRef resolver; uint16_t port; } HiveDiscovery;
static void resolved(DNSServiceRef s, DNSServiceFlags f, uint32_t i, DNSServiceErrorType e, const char *n, const char *h, uint16_t p, uint16_t l, const unsigned char *t, void *ctx) { if (!e) ((HiveDiscovery *)ctx)->port = ntohs(p); }
static void found(DNSServiceRef s, DNSServiceFlags f, uint32_t i, DNSServiceErrorType e, const char *n, const char *t, const char *d, void *ctx) {
    HiveDiscovery *disc = ctx;
    if (!e && (f & kDNSServiceFlagsAdd) && !disc->resolver) DNSServiceResolve(&disc->resolver, 0, i, n, t, d, resolved, ctx);
}
static uint16_t pairingPort(void) {
    HiveDiscovery d = {0}; DNSServiceRef br = NULL;
    if (DNSServiceBrowse(&br, 0, kDNSServiceInterfaceIndexLocalOnly, "_remotepairing._tcp", "local.", found, &d)) return 49152;
    NSDate *dl = [NSDate dateWithTimeIntervalSinceNow:5];
    while (!d.port && dl.timeIntervalSinceNow > 0) {
        int bfd = DNSServiceRefSockFD(br), rfd = d.resolver ? DNSServiceRefSockFD(d.resolver) : -1;
        if (bfd < 0) break;
        fd_set rd; FD_ZERO(&rd); FD_SET(bfd, &rd); if (rfd >= 0) FD_SET(rfd, &rd);
        struct timeval tv = { .tv_sec = 1 };
        if (select(MAX(bfd, rfd) + 1, &rd, NULL, NULL, &tv) < 0) break;
        if (FD_ISSET(bfd, &rd) && DNSServiceProcessResult(br)) break;
        if (rfd >= 0 && FD_ISSET(rfd, &rd) && DNSServiceProcessResult(d.resolver)) break;
    }
    if (d.resolver) DNSServiceRefDeallocate(d.resolver);
    DNSServiceRefDeallocate(br);
    return d.port ?: 49152;
}

@interface HiveMount : NSObject
+ (void)start:(NSURL *)idURL progress:(void (^)(NSString *))prog completion:(void (^)(BOOL))done;
@end
@implementation HiveMount
+ (void)startTunnel:(NETunnelProviderManager *)mgr idURL:(NSURL *)idURL progress:(void (^)(NSString *))prog completion:(void (^)(BOOL))done fail:(void (^)(NSString *))fail {
    NSError *se = nil;
    if (mgr.connection.status != NEVPNStatusConnected && mgr.connection.status != NEVPNStatusConnecting) [mgr.connection startVPNTunnelAndReturnError:&se];
    if (se) { fail(@"Couldn't start phone connection."); return; }
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        NSDate *dl = [NSDate dateWithTimeIntervalSinceNow:20];
        while (mgr.connection.status != NEVPNStatusConnected && dl.timeIntervalSinceNow > 0) [NSThread sleepForTimeInterval:0.1];
        if (mgr.connection.status != NEVPNStatusConnected) { fail(@"Phone connection didn't start."); return; }
        [self mount:idURL progress:prog completion:done];
    });
}
+ (void)start:(NSURL *)idURL progress:(void (^)(NSString *))prog completion:(void (^)(BOOL))done {
    void (^fail)(NSString *) = ^(NSString *m) { dispatch_async(dispatch_get_main_queue(), ^{ prog(m); done(NO); }); };
    [NSFileManager.defaultManager setAttributes:@{NSFileProtectionKey: NSFileProtectionCompleteUntilFirstUserAuthentication} ofItemAtPath:idURL.path error:nil];
    prog(@"Connecting phone control…");
    [NETunnelProviderManager loadAllFromPreferencesWithCompletionHandler:^(NSArray<NETunnelProviderManager *> *ms, NSError *err) {
        if (err) { fail(@"Couldn't load phone connection."); return; }
        NETunnelProviderManager *mgr = nil;
        for (NETunnelProviderManager *c in ms) {
            if ([c.protocolConfiguration isKindOfClass:NETunnelProviderProtocol.class] &&
                [((NETunnelProviderProtocol *)c.protocolConfiguration).providerBundleIdentifier isEqualToString:@"app.hive.xctrunner.loopback"]) { mgr = c; break; }
        }
        if (mgr && mgr.isEnabled) { [self startTunnel:mgr idURL:idURL progress:prog completion:done fail:fail]; return; }
        if (!mgr) {
            mgr = [NETunnelProviderManager new]; NETunnelProviderProtocol *p = [NETunnelProviderProtocol new];
            p.providerBundleIdentifier = @"app.hive.xctrunner.loopback"; p.serverAddress = @"This iPhone";
            mgr.protocolConfiguration = p; mgr.localizedDescription = @"Hive Phone Control";
        }
        mgr.enabled = YES;
        [mgr saveToPreferencesWithCompletionHandler:^(NSError *e) {
            if (e) { fail(@"Allow Hive's VPN connection to start phone control."); return; }
            [mgr loadFromPreferencesWithCompletionHandler:^(NSError *e2) {
                if (e2) { fail(@"Couldn't start phone connection."); return; }
                [self startTunnel:mgr idURL:idURL progress:prog completion:done fail:fail];
            }];
        }];
    }];
}
+ (void)mount:(NSURL *)idURL progress:(void (^)(NSString *))prog completion:(void (^)(BOOL))done {
    NSOperatingSystemVersion v = NSProcessInfo.processInfo.operatingSystemVersion;
    BOOL cryptex = v.majorVersion > 26 || (v.majorVersion == 26 && v.minorVersion >= 4);
    NSString *kind = cryptex ? @"Xcode_iOS_DDI_Cryptex" : @"Xcode_iOS_DDI_Personalized", *rev = @"a9ae4c1c47105d195d860badf04c0e2a835b99d8";
    NSURL *dir = [[[[NSFileManager.defaultManager URLsForDirectory:NSApplicationSupportDirectory inDomains:NSUserDomainMask].firstObject URLByAppendingPathComponent:@"DDI"] URLByAppendingPathComponent:rev] URLByAppendingPathComponent:kind];
    NSError *err = nil; [NSFileManager.defaultManager createDirectoryAtURL:dir withIntermediateDirectories:YES attributes:nil error:&err];
    if (err) { dispatch_async(dispatch_get_main_queue(), ^{ prog(@"Couldn't save phone control files."); done(NO); }); return; }
    NSMutableArray *files = [@[@"BuildManifest.plist", @"Image.dmg", @"Image.dmg.trustcache"] mutableCopy];
    if (cryptex) [files addObjectsFromArray:@[@"Image.dmg.cryptex_info", @"Image.dmg.root_hash"]];
    dispatch_async(dispatch_get_main_queue(), ^{ prog(@"Preparing phone control…"); });
    NSURLSessionConfiguration *cfg = NSURLSessionConfiguration.ephemeralSessionConfiguration; cfg.timeoutIntervalForRequest = 60; cfg.timeoutIntervalForResource = 600;
    NSURLSession *sess = [NSURLSession sessionWithConfiguration:cfg]; BOOL ok = YES;
    for (NSString *name in files) {
        NSURL *dst = [dir URLByAppendingPathComponent:name];
        if ([NSFileManager.defaultManager fileExistsAtPath:dst.path]) continue;
        NSString *url = [NSString stringWithFormat:@"https://raw.githubusercontent.com/doronz88/DeveloperDiskImage/%@/PersonalizedImages/%@/%@", rev, kind, name];
        dispatch_semaphore_t sem = dispatch_semaphore_create(0); __block BOOL saved = NO;
        [[sess downloadTaskWithURL:[NSURL URLWithString:url] completionHandler:^(NSURL *t, NSURLResponse *r, NSError *e) {
            if (!e && [(NSHTTPURLResponse *)r statusCode] == 200) saved = [NSFileManager.defaultManager moveItemAtURL:t toURL:dst error:nil];
            dispatch_semaphore_signal(sem);
        }] resume];
        dispatch_semaphore_wait(sem, DISPATCH_TIME_FOREVER);
        if (!saved) { ok = NO; break; }
    }
    [sess finishTasksAndInvalidate];
    if (!ok) { dispatch_async(dispatch_get_main_queue(), ^{ prog(@"Couldn't download phone control files."); done(NO); }); return; }
    int res = 0;
    for (int a = 0; a < 3; a++) {
        res = hive_mount_ddi(pairingPort(), idURL.path.fileSystemRepresentation, dir.path.fileSystemRepresentation, cryptex);
        if (res != 3 && res != 5 && res != 6 && res != 8 && res != 9) break;
        if (a < 2) [NSThread sleepForTimeInterval:a + 1];
    }
    dispatch_async(dispatch_get_main_queue(), ^{ if (res) prog([NSString stringWithFormat:@"Couldn't prepare phone control (code %d). Reopen Hive.", res]); done(res == 0); });
}
@end
#endif

@interface NSObject (HiveXCTestConfiguration)
+ (id)configurationFromCommandLineArguments:(NSArray *)a userDefaults:(NSUserDefaults *)d requiresTestBundleURL:(BOOL)r outError:(NSError **)e;
@end

@interface HiveLauncher : UIResponder <UIApplicationDelegate, UIWindowSceneDelegate>
@property(nonatomic) BOOL started, pairing, phoneControlRequested;
@property(nonatomic) NSUInteger pairingAttempt;
@property(nonatomic) UIBackgroundTaskIdentifier backgroundTask;
@end

@implementation HiveLauncher
- (BOOL)application:(UIApplication *)a didFinishLaunchingWithOptions:(NSDictionary *)o {
    self.backgroundTask = UIBackgroundTaskInvalid;
    __weak HiveLauncher *weakSelf = self;
    HiveLink.shared.onRequestPhoneControl = ^{ [weakSelf startPhoneControl]; };
    [NSNotificationCenter.defaultCenter addObserverForName:@"hive.developerPairingSynced" object:nil queue:NSOperationQueue.mainQueue usingBlock:^(NSNotification * _Nonnull n) {
        HiveLauncher *s = weakSelf;
        if (!s || s.started) return;
#if !TARGET_OS_SIMULATOR
        if (s.pairing) {
            hive_cancel_pair_on_device();
            s.pairing = NO;
            s.pairingAttempt += 1;
#if !HIVE_APPSTORE
            [HiveLink.shared setPairingKeepAlive:NO];
#endif
        }
#endif
#if !HIVE_APPSTORE
        if (HiveLink.shared.autoStartPhoneControl || s.phoneControlRequested) [HiveLink.shared requestPhoneControl];
#endif
    }];
    [HiveDashboard show];
    [HiveLink.shared start];
    return YES;
}
- (void)startPhoneControl {
    self.phoneControlRequested = YES;
    [self startWithForceRestart:YES];
}
- (void)maybeStartOnActive {
#if TARGET_OS_SIMULATOR
    if (NSProcessInfo.processInfo.environment[@"HIVE_PROBE"] || NSProcessInfo.processInfo.environment[@"HIVE_SMOKE"]) { [self start]; return; }
#else
    if (!self.started && !self.phoneControlRequested && HiveLink.shared.autoStartPhoneControl) {
        NSURL *docs = [NSFileManager.defaultManager URLsForDirectory:NSDocumentDirectory inDomains:NSUserDomainMask].firstObject;
        NSString *idPath = [docs URLByAppendingPathComponent:@"developer-pairing.plist"].path;
        if ([HiveLink.shared restoreDeveloperPairingIfNeededToPath:idPath]) { [HiveLink.shared requestPhoneControl]; return; }
    }
#endif
    if (self.phoneControlRequested) [self start];
}
- (BOOL)application:(UIApplication *)a openURL:(NSURL *)url options:(NSDictionary<UIApplicationOpenURLOptionsKey, id> *)o { return [HiveLink.shared handleOpenURL:url]; }
- (UISceneConfiguration *)application:(UIApplication *)a configurationForConnectingSceneSession:(UISceneSession *)s options:(UISceneConnectionOptions *)o {
    for (UIOpenURLContext *ctx in o.URLContexts) { [HiveLink.shared handleOpenURL:ctx.URL]; }
    UISceneConfiguration *c = [[UISceneConfiguration alloc] initWithName:@"Hive" sessionRole:s.role]; c.delegateClass = self.class; return c;
}
- (void)scene:(UIScene *)s openURLContexts:(NSSet<UIOpenURLContext *> *)URLContexts {
    for (UIOpenURLContext *ctx in URLContexts) { [HiveLink.shared handleOpenURL:ctx.URL]; }
}
- (void)endBg { if (self.backgroundTask != UIBackgroundTaskInvalid) { [UIApplication.sharedApplication endBackgroundTask:self.backgroundTask]; self.backgroundTask = UIBackgroundTaskInvalid; } }
- (void)keepBg { if (self.backgroundTask == UIBackgroundTaskInvalid) self.backgroundTask = [UIApplication.sharedApplication beginBackgroundTaskWithName:@"Hive Phone Control" expirationHandler:^{ [self endBg]; }]; }
- (void)applicationWillResignActive:(UIApplication *)a { [self keepBg]; [HiveLink.shared appWillResignActive]; }
- (void)sceneWillResignActive:(UIScene *)s { [(HiveLauncher *)UIApplication.sharedApplication.delegate keepBg]; [HiveLink.shared appWillResignActive]; }
- (void)applicationDidEnterBackground:(UIApplication *)a { [self keepBg]; [HiveLink.shared appDidEnterBackground]; }
- (void)sceneDidEnterBackground:(UIScene *)s { [(HiveLauncher *)UIApplication.sharedApplication.delegate keepBg]; [HiveLink.shared appDidEnterBackground]; }
- (void)applicationDidBecomeActive:(UIApplication *)a { [self endBg]; [HiveLink.shared appDidBecomeActive]; [self maybeStartOnActive]; }
- (void)sceneDidBecomeActive:(UIScene *)s { HiveLauncher *a = (HiveLauncher *)UIApplication.sharedApplication.delegate; [a endBg]; [HiveLink.shared appDidBecomeActive]; [a maybeStartOnActive]; }

- (void)start { [self startWithForceRestart:NO]; }
- (void)startWithForceRestart:(BOOL)forceRestart {
    if (self.started) return;
#if TARGET_OS_SIMULATOR
    self.started = YES; [self scheduleXCTest];
#else
    NSURL *docs = [NSFileManager.defaultManager URLsForDirectory:NSDocumentDirectory inDomains:NSUserDomainMask].firstObject;
    NSURL *idURL = [docs URLByAppendingPathComponent:@"developer-pairing.plist"];
    if (![HiveLink.shared restoreDeveloperPairingIfNeededToPath:idURL.path]) {
        [self pairOnDevice:idURL forceRestart:forceRestart];
        return;
    }
    self.started = YES;
    [HiveMount start:idURL progress:^(NSString *st) { HiveLink.shared.control = st; } completion:^(BOOL ok) { if (ok) [self scheduleXCTest]; else self.started = NO; }];
#endif
}

#if !TARGET_OS_SIMULATOR
static NSString *hivePairingFailureMessage(int rc) {
    switch (rc) {
        case 11: return @"Local Network access is blocked for Hive. Open Settings → Apps → Hive, turn on Local Network (keep Wi-Fi on), then tap Retry Phone Control.";
        case 6:  return @"Couldn’t advertise Hive for Developer Mode pairing. Keep Wi-Fi on, allow Local Network in Settings → Apps → Hive, or plug into your Mac once with Hive open.";
        case 3:  return @"Couldn’t open the local pairing listener (code 3). Tap Retry Phone Control, or plug into your Mac once with Hive open.";
        case 4:  return @"Pairing verification didn’t finish (code 4). Return to Hive and tap Retry Phone Control, or plug into your Mac once with Hive open.";
        case 9:  return @"Pairing timed out waiting for Developer Mode. Keep Wi-Fi & Local Network on, open Settings → Privacy & Security → Developer Mode > and tap Pair with Hive, or plug into your Mac once.";
        case 2:  return @"Couldn’t save developer-pairing.plist (code 2). Check device storage and tap Retry Phone Control.";
        default: return [NSString stringWithFormat:@"On-device pairing paused (code %d) — allow Local Network in Settings → Apps → Hive, keep Wi-Fi on, or plug into your Mac once with Hive open.", rc];
    }
}

- (void)pairOnDevice:(NSURL *)idURL forceRestart:(BOOL)forceRestart {
    if (![NSProcessInfo.processInfo isOperatingSystemAtLeastVersion:(NSOperatingSystemVersion){27, 0, 0}]) {
        HiveLink.shared.control = @"Plug iPhone into a computer running Hive once and tap Trust (iOS 27+ supports on-device pairing)."; return;
    }
    if (self.pairing && !forceRestart) {
        HiveLink.shared.control = @"Still waiting for pairing. Open Settings → Privacy & Security → tap Developer Mode (row with >), then tap Pair with Hive. If no Hive row appears, allow Local Network in Settings → Apps → Hive or plug into your Mac once.";
        return;
    }
    if (self.pairing) hive_cancel_pair_on_device();
    self.pairing = YES;
    NSUInteger attempt = ++self.pairingAttempt;
    [HiveLink.shared setPairingKeepAlive:YES];
    HiveLink.shared.control = @"Keep Developer Mode ON, tap into the Developer Mode row (Settings → Privacy & Security → Developer Mode >), then tap Pair with Hive. If no Hive row appears, enable Local Network in Settings → Apps → Hive (Wi-Fi on) or plug into your Mac once with Hive open.";
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        char dev[128] = {0};
        int rc = hive_pair_on_device(idURL.path.fileSystemRepresentation, dev, sizeof dev);
        NSString *udid = rc ? nil : [NSString stringWithUTF8String:dev];
        dispatch_async(dispatch_get_main_queue(), ^{
            if (attempt != self.pairingAttempt || rc == 12) return;
            self.pairing = NO;
            [HiveLink.shared setPairingKeepAlive:NO];
            if (udid) {
                NSData *plistData = [NSData dataWithContentsOfURL:idURL];
                if (plistData.length > 0) [HiveLink.shared backupDeveloperPairing:plistData udid:udid];
                [HiveLink.shared saveDeveloperIdentity:udid];
                [self start];
                return;
            }
            HiveLink.shared.control = hivePairingFailureMessage(rc);
        });
    });
}
#endif

- (void)scheduleXCTest {
    HiveLink.shared.control = @"Starting phone control…";
    CFRunLoopPerformBlock(CFRunLoopGetMain(), kCFRunLoopCommonModes, ^{ [self runXCTest]; });
    CFRunLoopWakeUp(CFRunLoopGetMain());
}

- (void)runXCTest {
    void *rt = NULL;
    for (NSString *p in @[[NSBundle.mainBundle.privateFrameworksPath stringByAppendingPathComponent:@"XCTest.framework/XCTest"], @"/System/Developer/Library/Frameworks/XCTest.framework/XCTest", @"/Developer/Library/Frameworks/XCTest.framework/XCTest"])
        if ((rt = dlopen(p.fileSystemRepresentation, RTLD_NOW | RTLD_GLOBAL))) break;
    void (*run)(id) = rt ? (void (*)(id))dlsym(rt, "_XCTestMain") : NULL;
    Class cfgCls = NSClassFromString(@"XCTestConfiguration");
    if (!run || !cfgCls) { HiveLink.shared.control = @"Couldn't load XCTest from developer image."; return; }
    NSURL *bundle = [NSBundle.mainBundle.builtInPlugInsURL URLByAppendingPathComponent:@"HivePhone.xctest"];
    @try {
        Class fac = NSClassFromString(@"XCTCommandLineToolHelper");
        NSError *err = nil; id cfg = nil;
        if ([fac respondsToSelector:@selector(configurationFromCommandLineArguments:userDefaults:requiresTestBundleURL:outError:)])
            cfg = [fac configurationFromCommandLineArguments:NSProcessInfo.processInfo.arguments userDefaults:NSUserDefaults.standardUserDefaults requiresTestBundleURL:NO outError:&err];
        if (err) { HiveLink.shared.control = @"Couldn't configure phone control."; return; }
        if (!cfg) { cfg = [cfgCls new]; [cfg setValue:@YES forKey:@"reportResultsToIDE"]; [cfg setValue:@NO forKey:@"testsDrivenByIDE"]; }
        [cfg setValue:bundle forKey:@"testBundleURL"];
        if (![cfg valueForKey:@"sessionIdentifier"]) [cfg setValue:NSUUID.UUID forKey:@"sessionIdentifier"];
        [cfg setValue:@YES forKey:@"initializeForUITesting"]; [cfg setValue:@YES forKey:@"testsMustRunOnMainThread"];
        run(cfg);
    } @catch (NSException *e) { HiveLink.shared.control = @"Couldn't start phone control."; }
}
@end

int main(int argc, char **argv) { @autoreleasepool { return UIApplicationMain(argc, argv, nil, NSStringFromClass(HiveLauncher.class)); } }
