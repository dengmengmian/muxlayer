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

typedef void (*MuxTransparentCallback)(void *context, const char *json);

static NSString *const kMuxActivationStateUnknown = @"unknown";
static NSString *gActivationState = @"unknown";
static NSString *gLastError = nil;
static id gRequestDelegate = nil;
static OSSystemExtensionRequest *gActiveRequest = nil;
static NETransparentProxyManager *gLastManager = nil;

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

static BOOL mux_extension_embedded(NSString *extensionId) {
    if (extensionId.length == 0) {
        return NO;
    }
    NSString *directory = [[[NSBundle mainBundle] bundlePath]
        stringByAppendingPathComponent:@"Contents/Library/SystemExtensions"];
    NSString *expected = [[directory stringByAppendingPathComponent:extensionId]
        stringByAppendingPathExtension:@"systemextension"];
    if ([[NSFileManager defaultManager] fileExistsAtPath:expected]) {
        return YES;
    }
    // Fall back to scanning the directory: the embedded bundle name normally
    // equals the bundle identifier, and the Info.plist check keeps a renamed
    // bundle honest.
    NSArray<NSString *> *entries = [[NSFileManager defaultManager] contentsOfDirectoryAtPath:directory error:NULL];
    for (NSString *entry in entries) {
        if (![entry.pathExtension isEqualToString:@"systemextension"]) {
            continue;
        }
        NSString *plistPath = [[directory stringByAppendingPathComponent:entry]
            stringByAppendingPathComponent:@"Contents/Info.plist"];
        NSDictionary *plist = [NSDictionary dictionaryWithContentsOfFile:plistPath];
        if ([plist[@"CFBundleIdentifier"] isEqualToString:extensionId]) {
            return YES;
        }
    }
    return NO;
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
    [NETransparentProxyManager loadAllFromPreferencesWithCompletionHandler:^(
        NSArray<NETransparentProxyManager *> *_Nullable managers, NSError *_Nullable error) {
        if (error) {
            completion(nil, error);
            return;
        }
        NETransparentProxyManager *match = nil;
        for (NETransparentProxyManager *manager in managers) {
            NEVPNProtocol *protocol = manager.protocolConfiguration;
            if (![protocol isKindOfClass:[NETunnelProviderProtocol class]]) {
                continue;
            }
            NETunnelProviderProtocol *provider = (NETunnelProviderProtocol *)protocol;
            if ([provider.providerBundleIdentifier isEqualToString:extensionId]) {
                match = manager;
                break;
            }
        }
        gLastManager = match;
        completion(match, nil);
    }];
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

void mux_transparent_host_status(const char *extension_id,
                                 MuxTransparentCallback callback, void *context) {
    NSString *requested = extension_id ? [NSString stringWithUTF8String:extension_id] : nil;
    NSString *extensionId = mux_extension_id(requested);
    BOOL embedded = mux_extension_embedded(extensionId);
    BOOL entitlement = mux_host_has_network_extension_entitlement();
    mux_find_manager(extensionId, ^(NETransparentProxyManager *_Nullable manager, NSError *_Nullable error) {
        NSMutableDictionary *payload = [@{
            @"host_bundle_id": mux_host_bundle_id(),
            @"extension_bundle_id": extensionId,
            @"embedded": @(embedded),
            @"host_entitlement": @(entitlement),
            @"system_extension_install_entitlement": @(mux_host_has_system_extension_install_entitlement()),
            @"activation_state": gActivationState ?: kMuxActivationStateUnknown,
            @"configured": @(manager != nil),
            @"enabled": @(manager != nil && manager.isEnabled),
            @"connection_state": manager ? mux_connection_state_name(manager.connection.status) : @"unconfigured",
        } mutableCopy];
        if (gLastError) {
            payload[@"last_error"] = gLastError;
        }
        if (error) {
            payload[@"load_error"] = @{@"domain": error.domain ?: @"", @"code": @(error.code), @"message": error.localizedDescription ?: @""};
        }
        mux_reply(callback, context, payload);
    });
}

void mux_transparent_host_activate(const char *extension_id,
                                   MuxTransparentCallback callback, void *context) {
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
    mux_submit_request(extensionId, @"activate", callback, context);
}

void mux_transparent_host_deactivate(const char *extension_id,
                                     MuxTransparentCallback callback, void *context) {
    NSString *requested = extension_id ? [NSString stringWithUTF8String:extension_id] : nil;
    NSString *extensionId = mux_extension_id(requested);
    gActivationState = @"deactivating";
    mux_submit_request(extensionId, @"deactivate", callback, context);
}

static void mux_start_tunnel_with_options(NETunnelProviderSession *session,
                                          NSDictionary *options,
                                          MuxTransparentCallback callback,
                                          void *context,
                                          int attempt) {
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
            mux_start_tunnel_with_options(session, options, callback, context, attempt + 1);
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

void mux_transparent_host_start(const char *extension_id, const char *options_json,
                                MuxTransparentCallback callback, void *context) {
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
            if (saveError) {
                mux_debug(@"save preferences failed: %@ %ld %@", saveError.domain, (long)saveError.code, saveError.localizedDescription);
                mux_reply(callback, context, mux_error_payload(saveError, @"preferences_save_failed"));
                return;
            }
            mux_debug(@"save preferences ok; connection class=%@", NSStringFromClass([target.connection class]));
            NETunnelProviderSession *session = (NETunnelProviderSession *)target.connection;
            mux_start_tunnel_with_options(session, options, callback, context, 0);
        }];
    });
}

void mux_transparent_host_stop(const char *extension_id,
                               MuxTransparentCallback callback, void *context) {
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

void mux_transparent_host_stop_cached(const char *extension_id) {
    NSString *requested = extension_id ? [NSString stringWithUTF8String:extension_id] : nil;
    NSString *extensionId = mux_extension_id(requested);
    NETransparentProxyManager *manager = gLastManager;
    if (!manager) {
        return;
    }
    NEVPNProtocol *protocol = manager.protocolConfiguration;
    if (![protocol isKindOfClass:[NETunnelProviderProtocol class]] ||
        ![((NETunnelProviderProtocol *)protocol).providerBundleIdentifier isEqualToString:extensionId]) {
        return;
    }
    [(NETunnelProviderSession *)manager.connection stopTunnel];
    mux_debug(@"stop tunnel requested from cached manager");
}

void mux_transparent_host_remove(const char *extension_id,
                                 MuxTransparentCallback callback, void *context) {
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
            if (removeError) {
                mux_reply(callback, context, mux_error_payload(removeError, @"preferences_remove_failed"));
                return;
            }
            mux_reply(callback, context, @{@"ok": @YES, @"state": @"removed"});
        }];
    });
}

void mux_transparent_host_send_message(const char *extension_id, const char *message_json,
                                       MuxTransparentCallback callback, void *context) {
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
        }];
        if (!sent) {
            mux_reply(callback, context, mux_error_payload(sendError, @"provider_message_failed"));
        }
    });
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
    [NETunnelProviderManager loadAllFromPreferencesWithCompletionHandler:^(
        NSArray<NETunnelProviderManager *> *_Nullable managers, NSError *_Nullable error) {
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
            if ([provider.providerBundleIdentifier isEqualToString:extensionId]) {
                match = manager;
                break;
            }
        }
        gLastTunManager = match;
        completion(match, nil);
    }];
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

void mux_tun_host_activate(const char *extension_id,
                           MuxTransparentCallback callback, void *context) {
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

void mux_tun_host_start(const char *extension_id, const char *options_json,
                        MuxTransparentCallback callback, void *context) {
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
            if (saveError) {
                mux_reply(callback, context, mux_error_payload(saveError, @"preferences_save_failed"));
                return;
            }
            NETunnelProviderSession *session = (NETunnelProviderSession *)target.connection;
            mux_start_tunnel_with_options(session, options, callback, context, 0);
        }];
    });
}

void mux_tun_host_stop_with_callback(const char *extension_id,
                                    MuxTransparentCallback callback, void *context) {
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
