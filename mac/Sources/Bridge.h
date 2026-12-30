// Imported into every Swift file by -import-objc-header.
#import "CGVirtualDisplay.h"
#include "softenc.h"

// Use the named C constant for app scope (zero in Swift's option set).
static inline CGError SBCompleteForAppOnly(CGDisplayConfigRef config) {
    return CGCompleteDisplayConfiguration(config, kCGConfigureForAppOnly);
}
