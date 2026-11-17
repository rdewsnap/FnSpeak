// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

#import <Foundation/Foundation.h>

NS_ASSUME_NONNULL_BEGIN

/// Runs `block` and returns the Objective-C exception it raised, or nil.
///
/// Swift can't catch these, and AVFoundation raises them for things that
/// aren't the app's fault: tapping a microphone whose format changed a moment
/// ago (AirPods reconnecting) aborts the whole app unless it is caught here.
NSException *_Nullable FNSCatch(void (NS_NOESCAPE ^block)(void));

NS_ASSUME_NONNULL_END
