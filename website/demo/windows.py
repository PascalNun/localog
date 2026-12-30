#!/usr/bin/env python3
"""List on-screen windows via CoreGraphics (no accessibility permission needed).

Prints one JSON object per line: {"id", "pid", "owner", "x", "y", "w", "h"}.
Used by the screenshot capture script to find the demo instance's window.
"""

import ctypes
import ctypes.util
import json

cg = ctypes.CDLL("/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics")
cf = ctypes.CDLL("/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation")


class CGRect(ctypes.Structure):
    _fields_ = [("x", ctypes.c_double), ("y", ctypes.c_double),
                ("w", ctypes.c_double), ("h", ctypes.c_double)]


cg.CGWindowListCopyWindowInfo.restype = ctypes.c_void_p
cg.CGWindowListCopyWindowInfo.argtypes = [ctypes.c_uint32, ctypes.c_uint32]
cf.CFArrayGetCount.restype = ctypes.c_long
cf.CFArrayGetCount.argtypes = [ctypes.c_void_p]
cf.CFArrayGetValueAtIndex.restype = ctypes.c_void_p
cf.CFArrayGetValueAtIndex.argtypes = [ctypes.c_void_p, ctypes.c_long]
cf.CFDictionaryGetValue.restype = ctypes.c_void_p
cf.CFDictionaryGetValue.argtypes = [ctypes.c_void_p, ctypes.c_void_p]
cf.CFNumberGetValue.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_void_p]
cf.CFStringGetCString.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_long, ctypes.c_uint32]
cf.CFRelease.argtypes = [ctypes.c_void_p]
cg.CGRectMakeWithDictionaryRepresentation.argtypes = [ctypes.c_void_p, ctypes.POINTER(CGRect)]

KCFNumberLongLong = 11
KCFStringEncodingUTF8 = 0x08000100


def key(name: str) -> ctypes.c_void_p:
    return ctypes.c_void_p.in_dll(cg, name)


def number(value) -> int:
    out = ctypes.c_longlong(0)
    cf.CFNumberGetValue(value, KCFNumberLongLong, ctypes.byref(out))
    return out.value


def string(value) -> str:
    buffer = ctypes.create_string_buffer(256)
    cf.CFStringGetCString(value, buffer, 256, KCFStringEncodingUTF8)
    return buffer.value.decode()


def windows() -> list[dict]:
    # kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements
    listing = cg.CGWindowListCopyWindowInfo(0x1 | 0x10, 0)
    result = []
    for index in range(cf.CFArrayGetCount(listing)):
        window = cf.CFArrayGetValueAtIndex(listing, index)
        bounds = CGRect()
        cg.CGRectMakeWithDictionaryRepresentation(
            cf.CFDictionaryGetValue(window, key("kCGWindowBounds")), ctypes.byref(bounds))
        owner = cf.CFDictionaryGetValue(window, key("kCGWindowOwnerName"))
        result.append({
            "id": number(cf.CFDictionaryGetValue(window, key("kCGWindowNumber"))),
            "pid": number(cf.CFDictionaryGetValue(window, key("kCGWindowOwnerPID"))),
            "owner": string(owner) if owner else "",
            "x": bounds.x, "y": bounds.y, "w": bounds.w, "h": bounds.h,
        })
    cf.CFRelease(listing)
    return result


if __name__ == "__main__":
    for window in windows():
        print(json.dumps(window))
