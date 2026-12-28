// Host-side macOS transparent proxy lifecycle.
//
// This file runs inside the Tauri host application process, because
// NETransparentProxyManager and OSSystemExtensionRequest must be called by the
// containing app. It is compiled by src-tauri/build.rs with ARC and exposes a
// small C ABI to Rust. Every asynchronous operation replies exactly once with
// a JSON object on the main queue.

#import <Foundation/Foundation.h>
#import <NetworkExtension/NetworkExtension.h>
#import <Security/Security.h>
#import <SystemExtensions/SystemExtensions.h>
#import <sys/stat.h>

typedef void (*MuxTransparentCallback)(void *context, const char *json);

static NSString *const kMuxActivationStateUnknown = @"unknown";
static NSString *gActivationState = @"unknown";
static NSString *gLastError = nil;
static id gRequestDelegate = nil;
static OSSystemExtensionRequest *gActiveRequest = nil;
static NETransparentProxyManager *gLastManager = nil;
static NETunnelProviderSession *gLastSession = nil;
static NSString *gManagerCacheExtensionId = nil;
static BOOL gManagerCacheLoaded = NO;
static uint64_t gManagerCacheGeneration = 0;
static long gManagerCacheDbStamp = 0;
static id gStatusObserver = nil;
static NSLock *gTransparentCacheLock = nil;

static void mux_debug(NSString *format, ...);

static NSLock *mux_cache_lock(void) {
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        gTransparentCacheLock = [[NSLock alloc] init];
    });
    return gTransparentCacheLock;
}

static long mux_system_extension_db_stamp(void) {
    struct stat info;
    if (stat("/Library/SystemExtensions/db.plist", &info) != 0) {
        return 0;
    }
    return (long)info.st_mtime ^ (long)info.st_size;
}

static uint64_t mux_cache_generation(void) {
    [mux_cache_lock() lock];
    uint64_t generation = gManagerCacheGeneration;
    [mux_cache_lock() unlock];
    return generation;
}

static BOOL mux_cache_generation_matches(uint64_t generation) {
    [mux_cache_lock() lock];
    BOOL matches = (gManagerCacheGeneration == generation);
    [mux_cache_lock() unlock];
    return matches;
}

static void mux_clear_manager_cache(void) {
    id oldObserver = nil;
    [mux_cache_lock() lock];
    oldObserver = gStatusObserver;
    gStatusObserver = nil;
    gLastManager = nil;
    gLastSession = nil;
    gManagerCacheExtensionId = nil;
    gManagerCacheLoaded = NO;
    gManagerCacheDbStamp = 0;
    gManagerCacheGeneration += 1;
    [mux_cache_lock() unlock];
    if (oldObserver) {
        [[NSNotificationCenter defaultCenter] removeObserver:oldObserver];
    }
}

static void mux_set_manager_cache(NSString *extensionId,
                                  NETransparentProxyManager * _Nullable manager) {
    NETunnelProviderSession *session = manager ? (NETunnelProviderSession *)manager.connection : nil;
    id observer = nil;
    if (session) {
        observer = [[NSNotificationCenter defaultCenter]
            addObserverForName:NEVPNStatusDidChangeNotification
                        object:session
                         queue:nil
                    usingBlock:^(__unused NSNotification *note) {
                        @autoreleasepool {
                            mux_debug(@"cached connection status changed; refreshing preferences");
                            mux_clear_manager_cache();
                        }
                    }];
    }
    long dbStamp = mux_system_extension_db_stamp();
    id oldObserver = nil;
    [mux_cache_lock() lock];
    oldObserver = gStatusObserver;
    gStatusObserver = observer;
    gLastManager = manager;
    gLastSession = session;
    gManagerCacheExtensionId = [extensionId copy];
    // A missing manager is cheap to re-check and must not hide preferences
    // created outside this app; only a configured manager/session is cached.
    gManagerCacheLoaded = (manager != nil);
    gManagerCacheDbStamp = dbStamp;
    gManagerCacheGeneration += 1;
    [mux_cache_lock() unlock];
    if (oldObserver) {
        [[NSNotificationCenter defaultCenter] removeObserver:oldObserver];
    }
}

/// Reads the cached manager/session only when it belongs to `extensionId`
/// and the system extension database has not changed since it was loaded.
/// Any mismatch invalidates the cache so the next caller reloads preferences.
static void mux_get_manager_cache(NSString *extensionId,
                                  BOOL *loaded,
                                  NETransparentProxyManager * _Nullable * _Nonnull manager,
                                  NETunnelProviderSession * _Nullable * _Nonnull session) {
    long dbStamp = mux_system_extension_db_stamp();
    BOOL invalidate = NO;
    [mux_cache_lock() lock];
    if (gManagerCacheLoaded &&
        (![gManagerCacheExtensionId isEqualToString:extensionId] ||
         gManagerCacheDbStamp != dbStamp)) {
        invalidate = YES;
    }
    BOOL usable = gManagerCacheLoaded && !invalidate;
    *loaded = usable;
    if (usable) {
        *manager = gLastManager;
        *session = gLastSession;
    } else {
        *manager = nil;
        *session = nil;
    }
    [mux_cache_lock() unlock];
    if (invalidate) {
        mux_clear_manager_cache();
    }
}

#ifdef MUXLAYER_TRANSPARENT_HOST_TESTING
uint64_t mux_transparent_host_test_cache_generation(void) {
    return mux_cache_generation();
}

BOOL mux_transparent_host_test_cache_generation_matches(uint64_t generation) {
    return mux_cache_generation_matches(generation);
}

void mux_transparent_host_test_cache_clear(void) {
    mux_clear_manager_cache();
}

BOOL mux_transparent_host_test_cache_set_nil(const char *extension_id) {
    if (!extension_id) {
        return NO;
    }
    NSString *extensionId = [NSString stringWithUTF8String:extension_id];
    mux_set_manager_cache(extensionId, nil);
    return YES;
}

BOOL mux_transparent_host_test_cache_get_loaded(const char *extension_id) {
    if (!extension_id) {
        return NO;
    }
    NSString *extensionId = [NSString stringWithUTF8String:extension_id];
    BOOL loaded = NO;
    NETransparentProxyManager *manager = nil;
    NETunnelProviderSession *session = nil;
    mux_get_manager_cache(extensionId, &loaded, &manager, &session);
    return loaded;
}
#endif

static void mux_debug(NSString *format, ...) {
    if (!getenv("MUXLAYER_TRANSPARENT_HOST_DEBUG")) {
        return;
    }
    va_list args;
    va_start(args, format);
    NSString *message = [[NSString alloc] initWithFormat:format arguments:args];
    va_end(args);
    fprintf(stderr, "[transparent-host] %s\n", message.UTF8String ?: "");
}

static void mux_reply(MuxTransparentCallback callback, void *context, NSDictionary *payload) {
    @autoreleasepool {
        if (!callback) {
            return;
        }
        NSData *data = [NSJSONSerialization dataWithJSONObject:payload options:0 error:NULL];
        if (!data) {
            callback(context, "{\"ok\":false,\"error\":\"host_serialize_failed\"}");
            return;
        }
        NSString *text = [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding];
        callback(context, text.UTF8String ?: "{}");
    }
}

static NSString *mux_host_bundle_id(void) {
    NSString *bundleId = [[NSBundle mainBundle] bundleIdentifier];
    return bundleId ?: @"";
}

static NSString *mux_extension_id(NSString *passed) {
    if (passed.length > 0) {
        return passed;
    }
    NSString *host = mux_host_bundle_id();
    if (host.length == 0) {
        return @"";
    }
    return [host stringByAppendingString:@".transparent"];
}

static NSString *mux_embedded_extension_path(NSString *extensionId) {
    if (extensionId.length == 0) {
        return nil;
    }
    NSString *directory = [[[NSBundle mainBundle] bundlePath]
        stringByAppendingPathComponent:@"Contents/Library/SystemExtensions"];
    NSString *expected = [[directory stringByAppendingPathComponent:extensionId]
        stringByAppendingPathExtension:@"systemextension"];
    if ([[NSFileManager defaultManager] fileExistsAtPath:expected]) {
        return expected;
    }
    // Fall back to scanning the directory: the embedded bundle name normally
    // equals the bundle identifier, and the Info.plist check keeps a renamed
    // bundle honest.
    NSArray<NSString *> *entries = [[NSFileManager defaultManager] contentsOfDirectoryAtPath:directory error:NULL];
    for (NSString *entry in entries) {
        if (![entry.pathExtension isEqualToString:@"systemextension"]) {
            continue;
        }
        NSString *path = [directory stringByAppendingPathComponent:entry];
        NSDictionary *plist = [NSDictionary dictionaryWithContentsOfFile:
            [path stringByAppendingPathComponent:@"Contents/Info.plist"]];
        if ([plist[@"CFBundleIdentifier"] isEqualToString:extensionId]) {
            return path;
        }
    }
    return nil;
}

static BOOL mux_extension_embedded(NSString *extensionId) {
    return mux_embedded_extension_path(extensionId) != nil;
}

static NSString *mux_hex_string(NSData *data) {
    if (![data isKindOfClass:[NSData class]]) {
        return nil;
    }
    const unsigned char *bytes = data.bytes;
    NSMutableString *hex = [NSMutableString stringWithCapacity:data.length * 2];
    for (NSUInteger index = 0; index < data.length; index++) {
        [hex appendFormat:@"%02x", bytes[index]];
    }
    return hex;
}

static NSDictionary *mux_static_code_info(NSString *bundlePath) {
    if (bundlePath.length == 0) {
        return nil;
    }
    SecStaticCodeRef code = NULL;
    OSStatus status = SecStaticCodeCreateWithPath(
        (__bridge CFURLRef)[NSURL fileURLWithPath:bundlePath],
        kSecCSDefaultFlags,
        &code);
    if (status != errSecSuccess || !code) {
        return nil;
    }
    CFDictionaryRef signing = NULL;
    status = SecCodeCopySigningInformation(code, kSecCSSigningInformation, &signing);
    CFRelease(code);
    if (status != errSecSuccess || !signing) {
        return nil;
    }
    NSDictionary *info = CFBridgingRelease(signing);
    return [info isKindOfClass:[NSDictionary class]] ? info : nil;
}

/// Compare the extension copy that macOS reports as active with the extension
/// embedded in this app bundle. The system extension database is read-only
/// evidence; a missing or unreadable database is reported as unverified.
static NSDictionary *mux_installed_extension_identity(NSString *extensionId,
                                                      NSString *embeddedCdhash,
                                                      NSString *embeddedVersion,
                                                      NSString *embeddedTeam) {
    NSDictionary *db = [NSDictionary dictionaryWithContentsOfFile:@"/Library/SystemExtensions/db.plist"];
    NSArray *extensions = [db isKindOfClass:[NSDictionary class]] ? db[@"extensions"] : nil;
    if (![extensions isKindOfClass:[NSArray class]]) {
        return @{
            @"found": @NO,
            @"state": @"unavailable",
            @"identity_match": @NO,
            @"identity_state": @"database_unavailable",
        };
    }
    NSDictionary *active = nil;
    NSDictionary *fallback = nil;
    for (id item in extensions) {
        if (![item isKindOfClass:[NSDictionary class]]) {
            continue;
        }
        NSDictionary *entry = (NSDictionary *)item;
        if (![entry[@"identifier"] isEqualToString:extensionId]) {
            continue;
        }
        NSString *state = [entry[@"state"] isKindOfClass:[NSString class]] ? entry[@"state"] : @"";
        if ([state isEqualToString:@"activated_enabled"]) {
            active = entry;
            break;
        }
        if (!fallback) {
            fallback = entry;
        }
    }
    NSDictionary *entry = active ?: fallback;
    if (!entry) {
        return @{
            @"found": @NO,
            @"state": @"not_installed",
            @"identity_match": @NO,
            @"identity_state": @"not_installed",
        };
    }
    NSDictionary *version = [entry[@"bundleVersion"] isKindOfClass:[NSDictionary class]]
        ? entry[@"bundleVersion"] : @{};
    NSString *shortVersion = [version[@"CFBundleShortVersionString"] isKindOfClass:[NSString class]]
        ? version[@"CFBundleShortVersionString"] : @"";
    NSDictionary *staged = [entry[@"stagedCdhashes"] isKindOfClass:[NSDictionary class]]
        ? entry[@"stagedCdhashes"] : @{};
    NSArray<NSString *> *cdhashKeys = staged.allKeys;
    NSString *cdhash = @"";
    BOOL cdhashMatch = NO;
    for (id key in cdhashKeys) {
        if (![key isKindOfClass:[NSString class]]) {
            continue;
        }
        if (cdhash.length == 0) {
            cdhash = key;
        }
        if (embeddedCdhash.length > 0 &&
            [key caseInsensitiveCompare:embeddedCdhash] == NSOrderedSame) {
            cdhashMatch = YES;
        }
    }
    NSString *state = [entry[@"state"] isKindOfClass:[NSString class]] ? entry[@"state"] : @"unknown";
    NSString *team = [entry[@"teamID"] isKindOfClass:[NSString class]] ? entry[@"teamID"] : @"";
    NSString *origin = [entry[@"originPath"] isKindOfClass:[NSString class]] ? entry[@"originPath"] : @"";
    BOOL activeEnabled = [state isEqualToString:@"activated_enabled"];
    BOOL teamMatch = embeddedTeam.length > 0 &&
        [team caseInsensitiveCompare:embeddedTeam] == NSOrderedSame;
    BOOL versionMatch = embeddedVersion.length > 0 &&
        [shortVersion isEqualToString:embeddedVersion];
    BOOL identityMatch = activeEnabled && cdhashMatch && versionMatch && teamMatch;
    NSString *identityState = identityMatch ? @"match" :
        (!activeEnabled ? @"not_activated" :
            (!versionMatch ? @"version_mismatch" :
                (!cdhashMatch ? @"cdhash_mismatch" : @"team_mismatch")));
    return @{
        @"found": @YES,
        @"state": state,
        @"version": shortVersion,
        @"cdhash": cdhash,
        @"origin": origin,
        @"team_id": team,
        @"identity_match": @(identityMatch),
        @"identity_state": identityState,
    };
}

static BOOL mux_host_has_network_extension_entitlement(void) {
    SecTaskRef task = SecTaskCreateFromSelf(kCFAllocatorDefault);
    if (!task) {
        return NO;
    }
    CFTypeRef value = SecTaskCopyValueForEntitlement(
        task, CFSTR("com.apple.developer.networking.networkextension"), NULL);
    CFRelease(task);
    if (!value) {
        return NO;
    }
    BOOL present = NO;
    if (CFGetTypeID(value) == CFArrayGetTypeID()) {
        CFArrayRef array = (CFArrayRef)value;
        CFIndex count = CFArrayGetCount(array);
        for (CFIndex index = 0; index < count; index++) {
            CFTypeRef entry = CFArrayGetValueAtIndex(array, index);
            if (CFGetTypeID(entry) == CFStringGetTypeID() &&
                (CFStringCompare((CFStringRef)entry, CFSTR("app-proxy-provider-systemextension"), 0) == kCFCompareEqualTo ||
                 CFStringCompare((CFStringRef)entry, CFSTR("app-proxy-provider"), 0) == kCFCompareEqualTo)) {
                present = YES;
                break;
            }
        }
    }
    CFRelease(value);
    return present;
}

static BOOL mux_host_has_system_extension_install_entitlement(void) {
    SecTaskRef task = SecTaskCreateFromSelf(kCFAllocatorDefault);
    if (!task) {
        return NO;
    }
    CFTypeRef value = SecTaskCopyValueForEntitlement(
        task, CFSTR("com.apple.developer.system-extension.install"), NULL);
    CFRelease(task);
    if (!value) {
        return NO;
    }
    BOOL present = NO;
    if (CFGetTypeID(value) == CFBooleanGetTypeID()) {
        present = CFBooleanGetValue((CFBooleanRef)value) ? YES : NO;
    }
    CFRelease(value);
    return present;
}

static NSString *mux_connection_state_name(NEVPNStatus status) {
    switch (status) {
        case NEVPNStatusInvalid: return @"invalid";
        case NEVPNStatusDisconnected: return @"disconnected";
        case NEVPNStatusConnecting: return @"connecting";
        case NEVPNStatusConnected: return @"connected";
        case NEVPNStatusReasserting: return @"reasserting";
        case NEVPNStatusDisconnecting: return @"disconnecting";
        default: return @"unknown";
    }
}

static void mux_find_manager(NSString *extensionId,
                             void (^completion)(NETransparentProxyManager * _Nullable manager,
                                                NSError * _Nullable error)) {
    NSString *requestedId = [extensionId copy];
    void (^completionCopy)(NETransparentProxyManager * _Nullable, NSError * _Nullable) = [completion copy];
    uint64_t generation = mux_cache_generation();
    dispatch_async(dispatch_get_main_queue(), ^{
        @autoreleasepool {
    [NETransparentProxyManager loadAllFromPreferencesWithCompletionHandler:^(
        NSArray<NETransparentProxyManager *> *_Nullable managers, NSError *_Nullable error) {
        @autoreleasepool {
            if (error) {
                completionCopy(nil, error);
                return;
            }
            NETransparentProxyManager *match = nil;
            for (NETransparentProxyManager *manager in managers) {
                NEVPNProtocol *protocol = manager.protocolConfiguration;
                if (![protocol isKindOfClass:[NETunnelProviderProtocol class]]) {
                    continue;
                }
                NETunnelProviderProtocol *provider = (NETunnelProviderProtocol *)protocol;
                if ([provider.providerBundleIdentifier isEqualToString:requestedId]) {
                    match = manager;
                    break;
                }
            }
            // A lifecycle operation or newer load invalidated this read while
            // it was in flight: never let the stale completion repopulate cache.
            if (mux_cache_generation_matches(generation)) {
                mux_set_manager_cache(extensionId, match);
            }
            completionCopy(match, nil);
        }
    }];
        }
    });
}

static NSDictionary *mux_error_payload(NSError *error, NSString *fallback) {
    if (!error) {
        return @{@"ok": @NO, @"error": fallback};
    }
    NSString *message = error.localizedDescription ?: fallback;
    return @{
        @"ok": @NO,
        @"error": fallback,
        @"domain": error.domain ?: @"",
        @"code": @(error.code),
        @"message": message,
    };
}

static NSString *mux_extension_error_code(NSError *error) {
    if (![error.domain isEqualToString:OSSystemExtensionErrorDomain]) {
        return @"activation_failed";
    }
    switch ((OSSystemExtensionErrorCode)error.code) {
        case OSSystemExtensionErrorMissingEntitlement:
            return @"missing_entitlement";
        case OSSystemExtensionErrorUnsupportedParentBundleLocation:
            return @"unsupported_bundle_location";
        case OSSystemExtensionErrorExtensionNotFound:
        case OSSystemExtensionErrorExtensionMissingIdentifier:
            return @"extension_not_found";
        case OSSystemExtensionErrorCodeSignatureInvalid:
            return @"signing_invalid";
        case OSSystemExtensionErrorValidationFailed:
            return @"validation_failed";
        case OSSystemExtensionErrorForbiddenBySystemPolicy:
            return @"forbidden_by_system_policy";
        case OSSystemExtensionErrorAuthorizationRequired:
            return @"user_approval_required";
        case OSSystemExtensionErrorDuplicateExtensionIdentifer:
            return @"duplicate_extension";
        default:
            return @"activation_failed";
    }
}

@interface MuxExtensionRequestDelegate : NSObject <OSSystemExtensionRequestDelegate>
@property (nonatomic, assign) MuxTransparentCallback callback;
@property (nonatomic, assign) void *context;
@property (nonatomic, copy) NSString *kind;
@property (nonatomic, assign) BOOL replied;
@end

@implementation MuxExtensionRequestDelegate

- (void)replyOnce:(NSDictionary *)payload {
    if (self.replied) {
        return;
    }
    self.replied = YES;
    mux_reply(self.callback, self.context, payload);
}

- (OSSystemExtensionReplacementAction)request:(OSSystemExtensionRequest *)request
    actionForReplacingExtension:(OSSystemExtensionProperties *)existing
                  withExtension:(OSSystemExtensionProperties *)ext {
    return OSSystemExtensionReplacementActionReplace;
}

- (void)requestNeedsUserApproval:(OSSystemExtensionRequest *)request {
    gActivationState = @"needs_user_approval";
    gLastError = @"user_approval_required";
    mux_clear_manager_cache();
    [self replyOnce:@{
        @"ok": @NO,
        @"state": @"needs_user_approval",
        @"error": @"user_approval_required",
        @"message": @"需要在系统设置中批准 MuxLayer 的网络扩展",
    }];
}

- (void)request:(OSSystemExtensionRequest *)request
    didFinishWithResult:(OSSystemExtensionRequestResult)result {
    if ([self.kind isEqualToString:@"deactivate"]) {
        gActivationState = (result == OSSystemExtensionRequestWillCompleteAfterReboot)
            ? @"deactivation_pending_reboot"
            : @"deactivated";
    } else {
        gActivationState = (result == OSSystemExtensionRequestWillCompleteAfterReboot)
            ? @"will_activate_after_reboot"
            : @"activated";
    }
    gLastError = nil;
    mux_clear_manager_cache();
    [self replyOnce:@{
        @"ok": @YES,
        @"state": gActivationState,
        @"reboot_required": @(result == OSSystemExtensionRequestWillCompleteAfterReboot),
    }];
}

- (void)request:(OSSystemExtensionRequest *)request didFailWithError:(NSError *)error {
    NSString *code = mux_extension_error_code(error);
    if ([self.kind isEqualToString:@"deactivate"]) {
        gActivationState = @"deactivation_failed";
    } else {
        gActivationState = code;
    }
    gLastError = code;
    mux_clear_manager_cache();
    NSMutableDictionary *payload = [mux_error_payload(error, code) mutableCopy];
    payload[@"state"] = gActivationState;
    [self replyOnce:payload];
}

@end

static void mux_submit_request(NSString *extensionId, NSString *kind,
                               MuxTransparentCallback callback, void *context) {
    MuxExtensionRequestDelegate *delegate = [[MuxExtensionRequestDelegate alloc] init];
    delegate.callback = callback;
    delegate.context = context;
    delegate.kind = kind;
    delegate.replied = NO;
    OSSystemExtensionRequest *request =
        [kind isEqualToString:@"deactivate"]
            ? [OSSystemExtensionRequest deactivationRequestForExtension:extensionId
                                                                  queue:dispatch_get_main_queue()]
            : [OSSystemExtensionRequest activationRequestForExtension:extensionId
                                                                 queue:dispatch_get_main_queue()];
    request.delegate = delegate;
    gRequestDelegate = delegate;
    gActiveRequest = request;
    [[OSSystemExtensionManager sharedManager] submitRequest:request];
}

static void mux_transparent_host_reply_status(MuxTransparentCallback callback,
                                               void *context,
                                               NSString *extensionId,
                                               BOOL embedded,
                                               NSString *embeddedVersion,
                                               NSString *embeddedCdhash,
                                               NSString *embeddedTeam,
                                               NSDictionary *installed,
                                               BOOL entitlement,
                                               NETransparentProxyManager * _Nullable manager,
                                               NETunnelProviderSession * _Nullable session,
                                               NSError * _Nullable error) {
    (void)embeddedTeam;
    NSMutableDictionary *payload = [@{
        @"host_bundle_id": mux_host_bundle_id(),
        @"extension_bundle_id": extensionId,
        @"embedded": @(embedded),
        @"host_entitlement": @(entitlement),
        @"system_extension_install_entitlement": @(mux_host_has_system_extension_install_entitlement()),
        @"activation_state": gActivationState ?: kMuxActivationStateUnknown,
        @"configured": @(manager != nil),
        @"enabled": @(manager != nil && manager.isEnabled),
        @"connection_state": session ? mux_connection_state_name(session.status) : (manager ? @"invalid" : @"unconfigured"),
        @"embedded_version": embeddedVersion ?: (id)[NSNull null],
        @"embedded_cdhash": embeddedCdhash ?: (id)[NSNull null],
        @"installed_found": installed[@"found"] ?: @NO,
        @"installed_version": installed[@"version"] ?: (id)[NSNull null],
        @"installed_cdhash": installed[@"cdhash"] ?: (id)[NSNull null],
        @"installed_state": installed[@"state"] ?: @"unavailable",
        @"installed_origin": installed[@"origin"] ?: (id)[NSNull null],
        @"identity_match": installed[@"identity_match"] ?: @NO,
        @"identity_state": installed[@"identity_state"] ?: @"unverified",
    } mutableCopy];
    if (gLastError) {
        payload[@"last_error"] = gLastError;
    }
    if (error) {
        payload[@"load_error"] = @{@"domain": error.domain ?: @"", @"code": @(error.code), @"message": error.localizedDescription ?: @""};
    }
    mux_reply(callback, context, payload);
}

void mux_transparent_host_status(const char *extension_id,
                                 MuxTransparentCallback callback, void *context) {
    @autoreleasepool {
        NSString *requested = extension_id ? [NSString stringWithUTF8String:extension_id] : nil;
        NSString *extensionId = mux_extension_id(requested);
        NSString *embeddedPath = mux_embedded_extension_path(extensionId);
        BOOL embedded = embeddedPath != nil;
        NSString *embeddedVersion = nil;
        NSString *embeddedCdhash = nil;
        NSString *embeddedTeam = nil;
        if (embedded) {
            NSDictionary *plist = [NSDictionary dictionaryWithContentsOfFile:
                [embeddedPath stringByAppendingPathComponent:@"Contents/Info.plist"]];
            if ([plist[@"CFBundleShortVersionString"] isKindOfClass:[NSString class]]) {
                embeddedVersion = plist[@"CFBundleShortVersionString"];
            }
            NSDictionary *codeInfo = mux_static_code_info(embeddedPath);
            if ([codeInfo[@"unique"] isKindOfClass:[NSData class]]) {
                embeddedCdhash = mux_hex_string(codeInfo[@"unique"]);
            }
            if ([codeInfo[@"teamid"] isKindOfClass:[NSString class]]) {
                embeddedTeam = codeInfo[@"teamid"];
            }
        }
        NSDictionary *installed = embedded
            ? mux_installed_extension_identity(extensionId, embeddedCdhash, embeddedVersion, embeddedTeam)
            : @{
                @"found": @NO,
                @"state": @"not_installed",
                @"identity_match": @NO,
                @"identity_state": @"embedded_unavailable",
            };
        BOOL entitlement = mux_host_has_network_extension_entitlement();
        BOOL loaded = NO;
        NETransparentProxyManager *manager = nil;
        NETunnelProviderSession *session = nil;
        mux_get_manager_cache(extensionId, &loaded, &manager, &session);
        if (loaded) {
            mux_transparent_host_reply_status(callback, context, extensionId, embedded,
                                              embeddedVersion, embeddedCdhash, embeddedTeam,
                                              installed, entitlement, manager, session, nil);
            return;
        }
        mux_find_manager(extensionId, ^(NETransparentProxyManager *_Nullable fresh, NSError *_Nullable error) {
            @autoreleasepool {
                BOOL cacheLoaded = NO;
                NETransparentProxyManager *cachedManager = nil;
                NETunnelProviderSession *cachedSession = nil;
                mux_get_manager_cache(extensionId, &cacheLoaded, &cachedManager, &cachedSession);
                mux_transparent_host_reply_status(callback, context, extensionId, embedded,
                                                  embeddedVersion, embeddedCdhash, embeddedTeam,
                                                  installed, entitlement,
                                                  cacheLoaded ? cachedManager : fresh,
                                                  cacheLoaded ? cachedSession : nil, error);
            }
        });
    }
}

void mux_transparent_host_activate(const char *extension_id,
                                   MuxTransparentCallback callback, void *context) {
    @autoreleasepool {
    NSString *requested = extension_id ? [NSString stringWithUTF8String:extension_id] : nil;
    NSString *extensionId = mux_extension_id(requested);
    if (!mux_extension_embedded(extensionId)) {
        gActivationState = @"extension_not_embedded";
        gLastError = @"extension_not_embedded";
        mux_reply(callback, context, @{
            @"ok": @NO,
            @"state": @"extension_not_embedded",
            @"error": @"extension_not_embedded",
            @"extension_bundle_id": extensionId,
        });
        return;
    }
    if (!mux_host_has_system_extension_install_entitlement()) {
        gActivationState = @"missing_entitlement";
        gLastError = @"missing_system_extension_entitlement";
        mux_reply(callback, context, @{
            @"ok": @NO,
            @"state": @"missing_entitlement",
            @"error": @"missing_system_extension_entitlement",
        });
        return;
    }
    gActivationState = @"requesting";
    mux_clear_manager_cache();
    mux_submit_request(extensionId, @"activate", callback, context);
    }
}

void mux_transparent_host_deactivate(const char *extension_id,
                                     MuxTransparentCallback callback, void *context) {
    @autoreleasepool {
    NSString *requested = extension_id ? [NSString stringWithUTF8String:extension_id] : nil;
    NSString *extensionId = mux_extension_id(requested);
    gActivationState = @"deactivating";
    mux_clear_manager_cache();
    mux_submit_request(extensionId, @"deactivate", callback, context);
    }
}

static void mux_start_tunnel_with_options(NETunnelProviderSession *session,
                                          NSDictionary *options,
                                          MuxTransparentCallback callback,
                                          void *context,
                                          int attempt) {
    @autoreleasepool {
    NEVPNStatus status = session.status;
    if (status == NEVPNStatusConnected || status == NEVPNStatusConnecting ||
        status == NEVPNStatusReasserting || status == NEVPNStatusDisconnecting) {
        if (attempt >= 24) {
            mux_debug(@"start tunnel stalled; previous status=%ld", (long)status);
            mux_reply(callback, context, @{
                @"ok": @NO,
                @"state": @"start_failed",
                @"error": @"tunnel_start_timeout",
                @"connection_state": mux_connection_state_name(status),
            });
            return;
        }
        mux_debug(@"restarting existing tunnel status=%ld attempt=%d", (long)status, attempt);
        [session stopTunnel];
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(250 * NSEC_PER_MSEC)),
                       dispatch_get_main_queue(), ^{
            @autoreleasepool {
                mux_start_tunnel_with_options(session, options, callback, context, attempt + 1);
            }
        });
        return;
    }
    NSError *startError = nil;
    BOOL started = [session startTunnelWithOptions:options andReturnError:&startError];
    if (!started) {
        mux_debug(@"start tunnel failed: %@ %ld %@", startError.domain, (long)startError.code, startError.localizedDescription);
        mux_reply(callback, context, mux_error_payload(startError, @"tunnel_start_failed"));
        return;
    }
    mux_debug(@"start tunnel ok status=%ld", (long)session.status);
    mux_reply(callback, context, @{
        @"ok": @YES,
        @"state": @"starting",
        @"connection_state": mux_connection_state_name(session.status),
    });
    }
}

void mux_transparent_host_start(const char *extension_id, const char *options_json,
                                MuxTransparentCallback callback, void *context) {
    @autoreleasepool {
    NSString *requested = extension_id ? [NSString stringWithUTF8String:extension_id] : nil;
    NSString *extensionId = mux_extension_id(requested);
    NSData *optionsData = [NSData dataWithBytes:options_json length:strlen(options_json)];
    NSDictionary *parsed = [NSJSONSerialization JSONObjectWithData:optionsData options:0 error:NULL];
    if (![parsed isKindOfClass:[NSDictionary class]] ||
        ![parsed[@"socketPath"] isKindOfClass:[NSString class]] ||
        ![parsed[@"token"] isKindOfClass:[NSString class]]) {
        mux_reply(callback, context, @{@"ok": @NO, @"state": @"start_failed", @"error": @"invalid_start_options"});
        return;
    }
    // Tell the provider which bundle/executable belongs to this host so it
    // never claims the gateway's own outbound sockets (avoids recursive
    // interception without changing system routes).
    NSMutableDictionary *options = [parsed mutableCopy];
    options[@"hostBundleId"] = mux_host_bundle_id();
    NSString *executablePath = [[NSBundle mainBundle] executablePath];
    if (executablePath.length > 0) {
        options[@"hostExecutablePath"] = executablePath;
    }
    mux_debug(@"start extension=%@ existing_options_keys=%@", extensionId, options.allKeys);
    mux_find_manager(extensionId, ^(NETransparentProxyManager *_Nullable manager, NSError *_Nullable error) {
        if (error) {
            mux_debug(@"load preferences failed: %@ %ld %@", error.domain, (long)error.code, error.localizedDescription);
            mux_reply(callback, context, mux_error_payload(error, @"preferences_load_failed"));
            return;
        }
        NETransparentProxyManager *target = manager;
        mux_debug(@"load preferences found=%@", manager ? @"yes" : @"no");
        if (!target) {
            target = [[NETransparentProxyManager alloc] init];
            target.localizedDescription = @"MuxLayer Transparent Proxy";
            NETunnelProviderProtocol *protocol = [[NETunnelProviderProtocol alloc] init];
            protocol.providerBundleIdentifier = extensionId;
            protocol.serverAddress = @"MuxLayer";
            protocol.providerConfiguration = @{@"protocolVersion": @1};
            target.protocolConfiguration = protocol;
        }
        target.enabled = YES;
        [target saveToPreferencesWithCompletionHandler:^(NSError *_Nullable saveError) {
            @autoreleasepool {
            if (saveError) {
                mux_debug(@"save preferences failed: %@ %ld %@", saveError.domain, (long)saveError.code, saveError.localizedDescription);
                mux_reply(callback, context, mux_error_payload(saveError, @"preferences_save_failed"));
                return;
            }
            mux_debug(@"save preferences ok; connection class=%@", NSStringFromClass([target.connection class]));
            mux_set_manager_cache(extensionId, target);
            NETunnelProviderSession *session = (NETunnelProviderSession *)target.connection;
            mux_start_tunnel_with_options(session, options, callback, context, 0);
            }
        }];
    });
    }
}

void mux_transparent_host_stop(const char *extension_id,
                               MuxTransparentCallback callback, void *context) {
    @autoreleasepool {
    NSString *requested = extension_id ? [NSString stringWithUTF8String:extension_id] : nil;
    NSString *extensionId = mux_extension_id(requested);
    mux_find_manager(extensionId, ^(NETransparentProxyManager *_Nullable manager, NSError *_Nullable error) {
        if (error) {
            mux_reply(callback, context, mux_error_payload(error, @"preferences_load_failed"));
            return;
        }
        if (manager) {
            [(NETunnelProviderSession *)manager.connection stopTunnel];
        }
        mux_reply(callback, context, @{
            @"ok": @YES,
            @"state": manager ? @"stopping" : @"not_configured",
            @"connection_state": manager ? mux_connection_state_name(manager.connection.status) : @"unconfigured",
        });
    });
    }
}

void mux_transparent_host_stop_cached(const char *extension_id) {
    @autoreleasepool {
    NSString *requested = extension_id ? [NSString stringWithUTF8String:extension_id] : nil;
    NSString *extensionId = mux_extension_id(requested);
    NETransparentProxyManager *manager = nil;
    NETunnelProviderSession *session = nil;
    [mux_cache_lock() lock];
    manager = gLastManager;
    session = gLastSession;
    [mux_cache_lock() unlock];
    if (!manager) {
        return;
    }
    NEVPNProtocol *protocol = manager.protocolConfiguration;
    if (![protocol isKindOfClass:[NETunnelProviderProtocol class]] ||
        ![((NETunnelProviderProtocol *)protocol).providerBundleIdentifier isEqualToString:extensionId]) {
        return;
    }
    if (session) {
        [session stopTunnel];
    }
    mux_debug(@"stop tunnel requested from cached manager");
    }
}

void mux_transparent_host_remove(const char *extension_id,
                                 MuxTransparentCallback callback, void *context) {
    @autoreleasepool {
    NSString *requested = extension_id ? [NSString stringWithUTF8String:extension_id] : nil;
    NSString *extensionId = mux_extension_id(requested);
    mux_find_manager(extensionId, ^(NETransparentProxyManager *_Nullable manager, NSError *_Nullable error) {
        if (error) {
            mux_reply(callback, context, mux_error_payload(error, @"preferences_load_failed"));
            return;
        }
        if (!manager) {
            mux_reply(callback, context, @{@"ok": @YES, @"state": @"not_configured"});
            return;
        }
        [(NETunnelProviderSession *)manager.connection stopTunnel];
        [manager removeFromPreferencesWithCompletionHandler:^(NSError *_Nullable removeError) {
            @autoreleasepool {
                if (removeError) {
                    mux_reply(callback, context, mux_error_payload(removeError, @"preferences_remove_failed"));
                    return;
                }
                mux_clear_manager_cache();
                mux_reply(callback, context, @{@"ok": @YES, @"state": @"removed"});
            }
        }];
    });
    }
}

void mux_transparent_host_send_message(const char *extension_id, const char *message_json,
                                       MuxTransparentCallback callback, void *context) {
    @autoreleasepool {
    NSString *requested = extension_id ? [NSString stringWithUTF8String:extension_id] : nil;
    NSString *extensionId = mux_extension_id(requested);
    NSString *message = message_json ? [NSString stringWithUTF8String:message_json] : nil;
    if (message.length == 0) {
        mux_reply(callback, context, @{@"ok": @NO, @"error": @"empty_message"});
        return;
    }
    mux_find_manager(extensionId, ^(NETransparentProxyManager *_Nullable manager, NSError *_Nullable error) {
        if (error) {
            mux_reply(callback, context, mux_error_payload(error, @"preferences_load_failed"));
            return;
        }
        if (!manager) {
            mux_reply(callback, context, @{@"ok": @NO, @"error": @"provider_not_configured"});
            return;
        }
        NETunnelProviderSession *session = (NETunnelProviderSession *)manager.connection;
        NSError *sendError = nil;
        BOOL sent = [session sendProviderMessage:[message dataUsingEncoding:NSUTF8StringEncoding]
                                   returnError:&sendError
                                 responseHandler:^(NSData *_Nullable responseData) {
            @autoreleasepool {
                if (!responseData) {
                    mux_reply(callback, context, @{@"ok": @NO, @"error": @"provider_no_reply"});
                    return;
                }
                NSString *response = [[NSString alloc] initWithData:responseData encoding:NSUTF8StringEncoding];
                NSData *parsed = [NSJSONSerialization JSONObjectWithData:responseData options:0 error:NULL];
                if (parsed) {
                    mux_reply(callback, context, @{@"ok": @YES, @"response": parsed});
                } else {
                    mux_reply(callback, context, @{@"ok": @NO, @"error": @"provider_invalid_reply", @"raw": response ?: @""});
                }
            }
        }];
        if (!sent) {
            mux_reply(callback, context, mux_error_payload(sendError, @"provider_message_failed"));
        }
    });
    }
}
// ── Native Packet Tunnel host lifecycle (TUN mode) ─────────────────────
//
// Same system-extension activation boundary as the transparent provider, but
// the network configuration is a NETunnelProviderManager whose provider bundle
// is the embedded Packet Tunnel system extension. Only the signed extension
// runs the packet filter; Rust still owns policy, DNS and egress.

static NSString *const kMuxTunActivationStateUnknown = @"unknown";
static NSString *gTunActivationState = @"unknown";
static NSString *gTunLastError = nil;
static id gTunRequestDelegate = nil;
static OSSystemExtensionRequest *gTunActiveRequest = nil;
static NETunnelProviderManager *gLastTunManager = nil;

static NSString *mux_tun_extension_id(NSString *passed) {
    if (passed.length > 0) {
        return passed;
    }
    NSString *host = mux_host_bundle_id();
    return host.length > 0 ? [host stringByAppendingString:@".tun"] : @"";
}

static BOOL mux_host_has_packet_tunnel_entitlement(void) {
    SecTaskRef task = SecTaskCreateFromSelf(kCFAllocatorDefault);
    if (!task) {
        return NO;
    }
    CFTypeRef value = SecTaskCopyValueForEntitlement(
        task, CFSTR("com.apple.developer.networking.networkextension"), NULL);
    CFRelease(task);
    if (!value) {
        return NO;
    }
    BOOL present = NO;
    if (CFGetTypeID(value) == CFArrayGetTypeID()) {
        CFArrayRef array = (CFArrayRef)value;
        CFIndex count = CFArrayGetCount(array);
        for (CFIndex index = 0; index < count; index++) {
            CFTypeRef entry = CFArrayGetValueAtIndex(array, index);
            if (CFGetTypeID(entry) == CFStringGetTypeID() &&
                (CFStringCompare((CFStringRef)entry, CFSTR("packet-tunnel-provider-systemextension"), 0) == kCFCompareEqualTo ||
                 CFStringCompare((CFStringRef)entry, CFSTR("packet-tunnel-provider"), 0) == kCFCompareEqualTo)) {
                present = YES;
                break;
            }
        }
    }
    CFRelease(value);
    return present;
}

static void mux_find_tun_manager(NSString *extensionId,
                                 void (^completion)(NETunnelProviderManager * _Nullable manager,
                                                    NSError * _Nullable error)) {
    NSString *requestedId = [extensionId copy];
    void (^completionCopy)(NETunnelProviderManager * _Nullable, NSError * _Nullable) = [completion copy];
    dispatch_async(dispatch_get_main_queue(), ^{
        @autoreleasepool {
    [NETunnelProviderManager loadAllFromPreferencesWithCompletionHandler:^(
        NSArray<NETunnelProviderManager *> *_Nullable managers, NSError *_Nullable error) {
        @autoreleasepool {
            if (error) {
                completion(nil, error);
                return;
            }
            NETunnelProviderManager *match = nil;
            for (NETunnelProviderManager *manager in managers) {
                NEVPNProtocol *protocol = manager.protocolConfiguration;
                if (![protocol isKindOfClass:[NETunnelProviderProtocol class]]) {
                    continue;
                }
                NETunnelProviderProtocol *provider = (NETunnelProviderProtocol *)protocol;
                if ([provider.providerBundleIdentifier isEqualToString:requestedId]) {
                    match = manager;
                    break;
                }
            }
            gLastTunManager = match;
            completionCopy(match, nil);
        }
    }];
        }
    });
}

@interface MuxTunExtensionRequestDelegate : NSObject <OSSystemExtensionRequestDelegate>
@property (nonatomic, assign) MuxTransparentCallback callback;
@property (nonatomic, assign) void *context;
@property (nonatomic, copy) NSString *kind;
@property (nonatomic, assign) BOOL replied;
@end

@implementation MuxTunExtensionRequestDelegate

- (void)replyOnce:(NSDictionary *)payload {
    if (self.replied) {
        return;
    }
    self.replied = YES;
    mux_reply(self.callback, self.context, payload);
}

- (OSSystemExtensionReplacementAction)request:(OSSystemExtensionRequest *)request
    actionForReplacingExtension:(OSSystemExtensionProperties *)existing
                  withExtension:(OSSystemExtensionProperties *)ext {
    return OSSystemExtensionReplacementActionReplace;
}

- (void)requestNeedsUserApproval:(OSSystemExtensionRequest *)request {
    gTunActivationState = @"needs_user_approval";
    gTunLastError = @"user_approval_required";
    [self replyOnce:@{
        @"ok": @NO,
        @"state": @"needs_user_approval",
        @"error": @"user_approval_required",
        @"message": @"需要在系统设置中批准 MuxLayer 的精简 TUN 网络扩展",
    }];
}

- (void)request:(OSSystemExtensionRequest *)request
    didFinishWithResult:(OSSystemExtensionRequestResult)result {
    if ([self.kind isEqualToString:@"deactivate"]) {
        gTunActivationState = (result == OSSystemExtensionRequestWillCompleteAfterReboot)
            ? @"deactivation_pending_reboot"
            : @"deactivated";
    } else {
        gTunActivationState = (result == OSSystemExtensionRequestWillCompleteAfterReboot)
            ? @"will_activate_after_reboot"
            : @"activated";
    }
    gTunLastError = nil;
    [self replyOnce:@{
        @"ok": @YES,
        @"state": gTunActivationState,
        @"reboot_required": @(result == OSSystemExtensionRequestWillCompleteAfterReboot),
    }];
}

- (void)request:(OSSystemExtensionRequest *)request didFailWithError:(NSError *)error {
    NSString *code = mux_extension_error_code(error);
    gTunActivationState = [self.kind isEqualToString:@"deactivate"]
        ? @"deactivation_failed" : code;
    gTunLastError = code;
    NSMutableDictionary *payload = [mux_error_payload(error, code) mutableCopy];
    payload[@"state"] = gTunActivationState;
    [self replyOnce:payload];
}

@end

static void mux_tun_submit_request(NSString *extensionId, NSString *kind,
                                   MuxTransparentCallback callback, void *context) {
    MuxTunExtensionRequestDelegate *delegate = [[MuxTunExtensionRequestDelegate alloc] init];
    delegate.callback = callback;
    delegate.context = context;
    delegate.kind = kind;
    delegate.replied = NO;
    OSSystemExtensionRequest *request =
        [kind isEqualToString:@"deactivate"]
            ? [OSSystemExtensionRequest deactivationRequestForExtension:extensionId
                                                                  queue:dispatch_get_main_queue()]
            : [OSSystemExtensionRequest activationRequestForExtension:extensionId
                                                                 queue:dispatch_get_main_queue()];
    request.delegate = delegate;
    gTunRequestDelegate = delegate;
    gTunActiveRequest = request;
    [[OSSystemExtensionManager sharedManager] submitRequest:request];
}

void mux_tun_host_status(const char *extension_id,
                         MuxTransparentCallback callback, void *context) {
    @autoreleasepool {
    NSString *requested = extension_id ? [NSString stringWithUTF8String:extension_id] : nil;
    NSString *extensionId = mux_tun_extension_id(requested);
    BOOL embedded = mux_extension_embedded(extensionId);
    BOOL entitlement = mux_host_has_packet_tunnel_entitlement();
    mux_find_tun_manager(extensionId, ^(NETunnelProviderManager *_Nullable manager, NSError *_Nullable error) {
        NSMutableDictionary *payload = [@{
            @"provider": @"packet_tunnel",
            @"host_bundle_id": mux_host_bundle_id(),
            @"extension_bundle_id": extensionId,
            @"embedded": @(embedded),
            @"host_entitlement": @(entitlement),
            @"system_extension_install_entitlement": @(mux_host_has_system_extension_install_entitlement()),
            @"activation_state": gTunActivationState ?: kMuxTunActivationStateUnknown,
            @"configured": @(manager != nil),
            @"enabled": @(manager != nil && manager.isEnabled),
            @"connection_state": manager ? mux_connection_state_name(manager.connection.status) : @"unconfigured",
        } mutableCopy];
        if (gTunLastError) {
            payload[@"last_error"] = gTunLastError;
        }
        if (error) {
            payload[@"load_error"] = @{@"domain": error.domain ?: @"", @"code": @(error.code), @"message": error.localizedDescription ?: @""};
        }
        mux_reply(callback, context, payload);
    });
    }
}

void mux_tun_host_activate(const char *extension_id,
                           MuxTransparentCallback callback, void *context) {
    @autoreleasepool {
    NSString *requested = extension_id ? [NSString stringWithUTF8String:extension_id] : nil;
    NSString *extensionId = mux_tun_extension_id(requested);
    if (!mux_extension_embedded(extensionId)) {
        gTunActivationState = @"extension_not_embedded";
        gTunLastError = @"extension_not_embedded";
        mux_reply(callback, context, @{
            @"ok": @NO,
            @"state": @"extension_not_embedded",
            @"error": @"extension_not_embedded",
            @"extension_bundle_id": extensionId,
        });
        return;
    }
    if (!mux_host_has_system_extension_install_entitlement()) {
        gTunActivationState = @"missing_entitlement";
        gTunLastError = @"missing_system_extension_entitlement";
        mux_reply(callback, context, @{
            @"ok": @NO,
            @"state": @"missing_entitlement",
            @"error": @"missing_system_extension_entitlement",
        });
        return;
    }
    if (!mux_host_has_packet_tunnel_entitlement()) {
        gTunActivationState = @"missing_entitlement";
        gTunLastError = @"missing_packet_tunnel_entitlement";
        mux_reply(callback, context, @{
            @"ok": @NO,
            @"state": @"missing_entitlement",
            @"error": @"missing_packet_tunnel_entitlement",
        });
        return;
    }
    gTunActivationState = @"requesting";
    mux_tun_submit_request(extensionId, @"activate", callback, context);
    }
}

void mux_tun_host_start(const char *extension_id, const char *options_json,
                        MuxTransparentCallback callback, void *context) {
    @autoreleasepool {
    NSString *requested = extension_id ? [NSString stringWithUTF8String:extension_id] : nil;
    NSString *extensionId = mux_tun_extension_id(requested);
    NSData *optionsData = [NSData dataWithBytes:options_json length:strlen(options_json)];
    NSDictionary *parsed = [NSJSONSerialization JSONObjectWithData:optionsData options:0 error:NULL];
    if (![parsed isKindOfClass:[NSDictionary class]] ||
        ![parsed[@"socketPath"] isKindOfClass:[NSString class]] ||
        ![parsed[@"token"] isKindOfClass:[NSString class]]) {
        mux_reply(callback, context, @{@"ok": @NO, @"state": @"start_failed", @"error": @"invalid_start_options"});
        return;
    }
    NSMutableDictionary *options = [parsed mutableCopy];
    options[@"hostBundleId"] = mux_host_bundle_id();
    NSString *executablePath = [[NSBundle mainBundle] executablePath];
    if (executablePath.length > 0) {
        options[@"hostExecutablePath"] = executablePath;
    }
    mux_find_tun_manager(extensionId, ^(NETunnelProviderManager *_Nullable manager, NSError *_Nullable error) {
        if (error) {
            mux_reply(callback, context, mux_error_payload(error, @"preferences_load_failed"));
            return;
        }
        NETunnelProviderManager *target = manager;
        if (!target) {
            target = [[NETunnelProviderManager alloc] init];
            target.localizedDescription = @"MuxLayer TUN";
            NETunnelProviderProtocol *protocol = [[NETunnelProviderProtocol alloc] init];
            protocol.providerBundleIdentifier = extensionId;
            protocol.serverAddress = @"MuxLayer";
            protocol.providerConfiguration = @{@"protocolVersion": @1};
            target.protocolConfiguration = protocol;
        }
        target.enabled = YES;
        [target saveToPreferencesWithCompletionHandler:^(NSError *_Nullable saveError) {
            @autoreleasepool {
            if (saveError) {
                mux_reply(callback, context, mux_error_payload(saveError, @"preferences_save_failed"));
                return;
            }
            NETunnelProviderSession *session = (NETunnelProviderSession *)target.connection;
            mux_start_tunnel_with_options(session, options, callback, context, 0);
            }
        }];
    });
    }
}

void mux_tun_host_stop_with_callback(const char *extension_id,
                                    MuxTransparentCallback callback, void *context) {
    @autoreleasepool {
    NSString *requested = extension_id ? [NSString stringWithUTF8String:extension_id] : nil;
    NSString *extensionId = mux_tun_extension_id(requested);
    mux_find_tun_manager(extensionId, ^(NETunnelProviderManager *_Nullable manager, NSError *_Nullable error) {
        if (error) {
            mux_reply(callback, context, mux_error_payload(error, @"preferences_load_failed"));
            return;
        }
        if (manager) {
            [(NETunnelProviderSession *)manager.connection stopTunnel];
        }
        mux_reply(callback, context, @{
            @"ok": @YES,
            @"state": manager ? @"stopping" : @"not_configured",
            @"connection_state": manager ? mux_connection_state_name(manager.connection.status) : @"unconfigured",
        });
    });
    }
}
