use std::path::{Path, PathBuf};
use crate::models::{BrowserType, CanvasNoiseMode, FingerprintConfig, OsType, WebRtcPolicy};

/// Computes a deterministic 32-bit seed from an arbitrary profile ID using FNV-1a.
pub fn profile_seed(profile_id: &str) -> u32 {
    let mut hash: u32 = 2166136261;
    for byte in profile_id.as_bytes() {
        hash ^= *byte as u32;
        hash = hash.wrapping_mul(16777619);
    }
    if hash == 0 {
        0xA37E_91B5
    } else {
        hash
    }
}

/// Extracts primary BCP-47 locale tag from an Accept-Language string
/// e.g. "pl-PL,pl;q=0.9,en-US;q=0.8" -> "pl-PL"
pub fn primary_locale(lang_header: &str) -> String {
    let first = lang_header
        .split(',')
        .next()
        .unwrap_or("en-US")
        .split(';')
        .next()
        .unwrap_or("en-US")
        .trim();
    if first.is_empty() {
        "en-US".to_string()
    } else {
        first.to_string()
    }
}

pub fn parse_languages_list(lang_header: &str) -> Vec<String> {
    let mut list: Vec<String> = lang_header
        .split(',')
        .filter_map(|part| {
            let tag = part.split(';').next()?.trim();
            if tag.is_empty() {
                None
            } else {
                Some(tag.to_string())
            }
        })
        .collect();
    if list.is_empty() {
        list.push("en-US".to_string());
        list.push("en".to_string());
    }
    list
}

pub fn extract_chrome_major(user_agent: &str, fallback_ver: &str) -> String {
    if let Some(idx) = user_agent.find("Chrome/") {
        let rest = &user_agent[idx + 7..];
        let major = rest.split('.').next().unwrap_or("159").trim();
        if major.chars().all(|c| c.is_ascii_digit()) && !major.is_empty() {
            return major.to_string();
        }
    }
    let fb = fallback_ver.split('.').next().unwrap_or("159").trim();
    if fb.is_empty() {
        "159".to_string()
    } else {
        fb.to_string()
    }
}

/// Chromium Device Memory API strictly buckets values into 0.25, 0.5, 1, 2, 4, or 8 GB.
/// Emitting 16 or 32 directly exposes JS fingerprint spoofing to anti-bot checks.
pub fn clamp_device_memory_gb(gb: u32) -> f64 {
    if gb >= 8 {
        8.0
    } else if gb >= 4 {
        4.0
    } else if gb >= 2 {
        2.0
    } else if gb >= 1 {
        1.0
    } else {
        0.5
    }
}

pub fn extract_chrome_full_version(fp: &FingerprintConfig, major: &str) -> String {
    let trimmed = fp.browser_version.trim();
    if trimmed.starts_with(&format!("{}.", major)) && trimmed.split('.').count() == 4 {
        trimmed.to_string()
    } else {
        format!("{}.0.0.0", major)
    }
}

/// Shared Chromium Client Hints metadata used identically by both HTTP CDP overrides
/// and MAIN-world `navigator.userAgentData` so Sec-CH-UA headers never disagree with JS.
pub fn build_user_agent_metadata_value(fp: &FingerprintConfig) -> serde_json::Value {
    let major = extract_chrome_major(&fp.user_agent, &fp.browser_version);
    let full_version = extract_chrome_full_version(fp, &major);
    let brand_name = match fp.browser_type {
        BrowserType::Edge => "Microsoft Edge",
        BrowserType::Brave => "Brave",
        BrowserType::Chrome => "Google Chrome",
    };

    let (platform, platform_ver, arch) = match fp.os_type {
        OsType::Windows => ("Windows", "15.0.0", "x86"),
        OsType::Macos => ("macOS", "14.7.2", "arm"),
        OsType::Linux => ("Linux", "6.8.0", "x86"),
    };

    serde_json::json!({
        "brands": [
            { "brand": "Not(A:Brand", "version": "99" },
            { "brand": "Chromium", "version": major },
            { "brand": brand_name, "version": major }
        ],
        "fullVersionList": [
            { "brand": "Not(A:Brand", "version": "99.0.0.0" },
            { "brand": "Chromium", "version": full_version },
            { "brand": brand_name, "version": full_version }
        ],
        "platform": platform,
        "platformVersion": platform_ver,
        "architecture": arch,
        "model": "",
        "mobile": false,
        "bitness": "64",
        "wow64": false
    })
}

pub fn deterministic_webgl_profile(os_type: &OsType, seed: u32) -> (&'static str, &'static str) {
    match os_type {
        OsType::Macos => {
            const MAC_GPUS: &[(&str, &str)] = &[
                ("Apple Inc.", "Apple M1"),
                ("Apple Inc.", "Apple M1 Pro"),
                ("Apple Inc.", "Apple M2"),
                ("Apple Inc.", "Apple M3"),
                ("Intel Inc.", "Intel(R) Iris(TM) Plus Graphics 655"),
            ];
            MAC_GPUS[(seed as usize) % MAC_GPUS.len()]
        }
        OsType::Linux => {
            const LINUX_GPUS: &[(&str, &str)] = &[
                ("Mesa", "ANGLE (Intel, Mesa Intel(R) UHD Graphics 630 (CFL GT2), OpenGL 4.6)"),
                ("Mesa", "ANGLE (AMD, AMD Radeon RX 6600 (navi23, LLVM 15.0.7), OpenGL 4.6)"),
                ("Mesa", "ANGLE (Intel, Mesa Intel(R) Xe Graphics (TGL GT2), OpenGL 4.6)"),
            ];
            LINUX_GPUS[(seed as usize) % LINUX_GPUS.len()]
        }
        OsType::Windows => {
            const WIN_GPUS: &[(&str, &str)] = &[
                ("Google Inc. (NVIDIA)", "ANGLE (NVIDIA, NVIDIA GeForce RTX 3060 (0x00002504) Direct3D11 vs_5_0 ps_5_0, D3D11)"),
                ("Google Inc. (NVIDIA)", "ANGLE (NVIDIA, NVIDIA GeForce GTX 1660 SUPER (0x000021C4) Direct3D11 vs_5_0 ps_5_0, D3D11)"),
                ("Google Inc. (NVIDIA)", "ANGLE (NVIDIA, NVIDIA GeForce RTX 4060 (0x00002882) Direct3D11 vs_5_0 ps_5_0, D3D11)"),
                ("Google Inc. (Intel)", "ANGLE (Intel, Intel(R) UHD Graphics 770 (0x00004680) Direct3D11 vs_5_0 ps_5_0, D3D11)"),
                ("Google Inc. (Intel)", "ANGLE (Intel, Intel(R) Iris(R) Xe Graphics (0x00009A49) Direct3D11 vs_5_0 ps_5_0, D3D11)"),
                ("Google Inc. (AMD)", "ANGLE (AMD, AMD Radeon RX 6700 XT (0x000073DF) Direct3D11 vs_5_0 ps_5_0, D3D11)"),
            ];
            WIN_GPUS[(seed as usize) % WIN_GPUS.len()]
        }
    }
}

pub fn generate_spoof_js(profile_id: &str, fp: &FingerprintConfig, proxy_active: bool) -> String {
    let seed = profile_seed(profile_id);
    let langs = parse_languages_list(&fp.language);
    let primary_lang = primary_locale(&fp.language);
    let major = extract_chrome_major(&fp.user_agent, &fp.browser_version);
    let (webgl_vendor, webgl_renderer) = deterministic_webgl_profile(&fp.os_type, seed);

    let nav_platform = match fp.os_type {
        OsType::Windows => "Win32",
        OsType::Macos => "MacIntel",
        OsType::Linux => "Linux x86_64",
    };

    let ua_platform = match fp.os_type {
        OsType::Windows => "Windows",
        OsType::Macos => "macOS",
        OsType::Linux => "Linux",
    };

    let ua_platform_ver = match fp.os_type {
        OsType::Windows => "15.0.0",
        OsType::Macos => "14.7.2",
        OsType::Linux => "6.8.0",
    };

    let ua_arch = match fp.os_type {
        OsType::Macos => "arm",
        _ => "x86",
    };

    let brand_name = match fp.browser_type {
        BrowserType::Edge => "Microsoft Edge",
        BrowserType::Brave => "Brave",
        BrowserType::Chrome => "Google Chrome",
    };

    let canvas_mode = match fp.canvas_noise {
        CanvasNoiseMode::Noise => "noise",
        CanvasNoiseMode::Block => "block",
        CanvasNoiseMode::Off => "off",
    };

    let webrtc_mode = if matches!(fp.webrtc_policy, WebRtcPolicy::Disabled) {
        "disabled"
    } else if proxy_active || matches!(fp.webrtc_policy, WebRtcPolicy::DisableNonProxiedUdp) {
        "scrub_local"
    } else {
        "default"
    };

    let clamped_memory = clamp_device_memory_gb(fp.device_memory_gb);
    let ua_meta = build_user_agent_metadata_value(fp);
    let ua_full_version = extract_chrome_full_version(fp, &major);

    let cfg_json = serde_json::json!({
        "seed": seed,
        "userAgent": fp.user_agent,
        "platform": nav_platform,
        "uaPlatform": ua_platform,
        "uaPlatformVer": ua_platform_ver,
        "uaArch": ua_arch,
        "uaMajor": major,
        "uaFullVersion": ua_full_version,
        "brandName": brand_name,
        "brands": ua_meta["brands"],
        "fullVersionList": ua_meta["fullVersionList"],
        "language": primary_lang,
        "languages": langs,
        "hardwareConcurrency": fp.hardware_concurrency,
        "deviceMemory": clamped_memory,
        "doNotTrack": fp.do_not_track,
        "screenWidth": fp.screen_width,
        "screenHeight": fp.screen_height,
        "dpr": fp.device_pixel_ratio,
        "timezone": fp.timezone,
        "canvasMode": canvas_mode,
        "webglNoise": fp.webgl_noise,
        "webglVendor": webgl_vendor,
        "webglRenderer": webgl_renderer,
        "audioNoise": fp.audio_noise,
        "webrtcMode": webrtc_mode,
        "geolocation": fp.geolocation,
    });

    format!(
        r#"(() => {{
  'use strict';
  const GUARD_SYM = Symbol.for('__v8_ctx_init');
  if (window[GUARD_SYM]) return;
  try {{
    Object.defineProperty(window, GUARD_SYM, {{
      value: true,
      configurable: false,
      enumerable: false,
      writable: false
    }});
  }} catch (_) {{}}

  const CFG = {cfg};

  // Native toString & Proxy function wrapper registry (avoids .prototype leakage)
  const nativeFnMap = new WeakMap();
  const origToString = Function.prototype.toString;
  const maskAsNative = (implFn, name, origTarget) => {{
    const label = name || (origTarget && origTarget.name) || (implFn && implFn.name) || '';
    if (origTarget && typeof origTarget === 'function') {{
      try {{
        const wrapped = new Proxy(origTarget, {{
          apply(_target, thisArg, args) {{
            return implFn.apply(thisArg, args);
          }}
        }});
        nativeFnMap.set(wrapped, `function ${{label}}() {{ [native code] }}`);
        return wrapped;
      }} catch (_) {{}}
    }}
    try {{
      if (label && typeof implFn === 'function') {{
        Object.defineProperty(implFn, 'name', {{ value: label, configurable: true }});
      }}
      nativeFnMap.set(implFn, `function ${{label}}() {{ [native code] }}`);
    }} catch (_) {{}}
    return implFn;
  }};

  const patchedToString = new Proxy(origToString, {{
    apply(target, thisArg, args) {{
      if (nativeFnMap.has(thisArg)) {{
        return nativeFnMap.get(thisArg);
      }}
      return Reflect.apply(target, thisArg, args);
    }}
  }});
  nativeFnMap.set(patchedToString, 'function toString() {{ [native code] }}');
  try {{
    Function.prototype.toString = patchedToString;
  }} catch (_) {{}}

  const defGetter = (target, prop, getter) => {{
    if (!target) return;
    try {{
      const existing = Object.getOwnPropertyDescriptor(target, prop);
      const origGet = existing && typeof existing.get === 'function' ? existing.get : null;
      const fn = maskAsNative(getter, `get ${{prop}}`, origGet);
      Object.defineProperty(target, prop, {{
        get: fn,
        enumerable: existing ? existing.enumerable : true,
        configurable: true
      }});
    }} catch (_) {{}}
  }};

  // Deterministic PRNG (Mulberry32)
  const makePrng = (seedInput) => {{
    let a = (seedInput >>> 0) || 1;
    return () => {{
      a |= 0;
      a = (a + 0x6D2B79F5) | 0;
      let t = Math.imul(a ^ (a >>> 15), 1 | a);
      t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
      return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
    }};
  }};

  // 1. Navigator spoofing — only wrap properties that do not already match native C++/CDP values
  try {{
    const navProto = Navigator.prototype;
    if (navigator.webdriver) {{
      defGetter(navProto, 'webdriver', () => false);
    }}
    if (navigator.userAgent !== CFG.userAgent) {{
      defGetter(navProto, 'userAgent', () => CFG.userAgent);
      defGetter(navProto, 'appVersion', () => CFG.userAgent.replace(/^Mozilla\//, ''));
    }}
    if (navigator.platform !== CFG.platform) {{
      defGetter(navProto, 'platform', () => CFG.platform);
    }}
    if (navigator.language !== CFG.language) {{
      defGetter(navProto, 'language', () => CFG.language);
    }}
    if (!Array.isArray(navigator.languages) || navigator.languages.join(',') !== CFG.languages.join(',')) {{
      defGetter(navProto, 'languages', () => Object.freeze([...CFG.languages]));
    }}
    if (navigator.hardwareConcurrency !== CFG.hardwareConcurrency) {{
      defGetter(navProto, 'hardwareConcurrency', () => CFG.hardwareConcurrency);
    }}
    if (navigator.deviceMemory !== CFG.deviceMemory) {{
      defGetter(navProto, 'deviceMemory', () => CFG.deviceMemory);
    }}
    const expectedDnt = CFG.doNotTrack ? '1' : null;
    if (navigator.doNotTrack !== expectedDnt) {{
      defGetter(navProto, 'doNotTrack', () => expectedDnt);
    }}
    if (navigator.vendor !== 'Google Inc.') {{
      defGetter(navProto, 'vendor', () => 'Google Inc.');
    }}

    const brands = CFG.brands;
    const fullVersionList = CFG.fullVersionList;
    const existingUad = navigator.userAgentData;
    const uadAlreadyAligned = Boolean(
      existingUad &&
      existingUad.platform === CFG.uaPlatform &&
      Array.isArray(existingUad.brands) &&
      existingUad.brands.some((b) => b && b.brand === CFG.brandName && b.version === CFG.uaMajor)
    );
    if (!uadAlreadyAligned) {{
      const uadProto = window.NavigatorUAData ? window.NavigatorUAData.prototype : Object.prototype;
      const uaDataObj = Object.create(uadProto);
      const nativeGetHighEntropy = uadProto && typeof uadProto.getHighEntropyValues === 'function'
        ? uadProto.getHighEntropyValues
        : null;
      const nativeToJson = uadProto && typeof uadProto.toJSON === 'function'
        ? uadProto.toJSON
        : null;
      Object.defineProperties(uaDataObj, {{
        brands: {{ value: Object.freeze(brands.map((b) => Object.freeze({{ ...b }}))), enumerable: true }},
        mobile: {{ value: false, enumerable: true }},
        platform: {{ value: CFG.uaPlatform, enumerable: true }},
        getHighEntropyValues: {{
          value: maskAsNative(async (hints) => {{
            const res = {{ brands, mobile: false, platform: CFG.uaPlatform }};
            if (Array.isArray(hints)) {{
              if (hints.includes('architecture')) res.architecture = CFG.uaArch;
              if (hints.includes('bitness')) res.bitness = '64';
              if (hints.includes('model')) res.model = '';
              if (hints.includes('platformVersion')) res.platformVersion = CFG.uaPlatformVer;
              if (hints.includes('uaFullVersion')) res.uaFullVersion = CFG.uaFullVersion;
              if (hints.includes('fullVersionList')) res.fullVersionList = fullVersionList;
              if (hints.includes('wow64')) res.wow64 = false;
              if (hints.includes('formFactors')) res.formFactors = ['Desktop'];
            }}
            return res;
          }}, 'getHighEntropyValues', nativeGetHighEntropy),
          enumerable: true
        }},
        toJSON: {{
          value: maskAsNative(() => ({{ brands, mobile: false, platform: CFG.uaPlatform }}), 'toJSON', nativeToJson),
          enumerable: true
        }}
      }});
      defGetter(navProto, 'userAgentData', () => uaDataObj);
    }}
  }} catch (_) {{}}

  // 2. Screen & DevicePixelRatio consistency (only patch when mismatched)
  try {{
    const scrProto = Screen.prototype;
    const availH = Math.max(400, CFG.screenHeight - (CFG.uaPlatform === 'Windows' ? 40 : 28));
    if (screen.width !== CFG.screenWidth || screen.height !== CFG.screenHeight) {{
      defGetter(scrProto, 'width', () => CFG.screenWidth);
      defGetter(scrProto, 'height', () => CFG.screenHeight);
      defGetter(scrProto, 'availWidth', () => CFG.screenWidth);
      defGetter(scrProto, 'availHeight', () => availH);
      defGetter(scrProto, 'availLeft', () => 0);
      defGetter(scrProto, 'availTop', () => (CFG.uaPlatform === 'macOS' ? 28 : 0));
      defGetter(scrProto, 'colorDepth', () => 24);
      defGetter(scrProto, 'pixelDepth', () => 24);
    }}
    if (CFG.dpr > 0 && Math.abs((window.devicePixelRatio || 1) - CFG.dpr) > 0.01) {{
      defGetter(window, 'devicePixelRatio', () => CFG.dpr);
    }}
  }} catch (_) {{}}

  // 3. Deterministic Canvas 2D Noise / Block (alpha-safe & OffscreenCanvas synced)
  if (CFG.canvasMode !== 'off') {{
    try {{
      const twoDCanvases = new WeakSet();
      const origGetContext = HTMLCanvasElement.prototype.getContext;
      HTMLCanvasElement.prototype.getContext = maskAsNative(function getContext(kind) {{
        const ctx = origGetContext.apply(this, arguments);
        if (ctx && kind === '2d') {{
          twoDCanvases.add(this);
        }}
        return ctx;
      }}, 'getContext', origGetContext);

      const applyDeterministicNoise = (data, w, h) => {{
        if (!data || w < 4 || h < 4) return;
        if (CFG.canvasMode === 'block') {{
          data.fill(0);
          return;
        }}
        // Only apply +/-1 LSB noise to edge / anti-aliased pixels (never flat solid fills or empty rects)
        // and use local pixel color hash so partial getImageData() slices stay 100% consistent.
        let modified = 0;
        const limit = 8;
        const seedMix = (CFG.seed >>> 0) || 1;
        for (let y = 1; y < h - 1 && modified < limit; y++) {{
          for (let x = 1; x < w - 1 && modified < limit; x++) {{
            const idx = (y * w + x) * 4;
            const a = data[idx + 3];
            if (a < 24) continue;
            const prevIdx = idx - 4;
            const edgeScore =
              Math.abs(data[idx] - data[prevIdx]) +
              Math.abs(data[idx + 1] - data[prevIdx + 1]) +
              Math.abs(data[idx + 2] - data[prevIdx + 2]);
            const isSemiAlpha = a >= 24 && a <= 252;
            if (!isSemiAlpha && edgeScore < 12) continue;

            const hMix = ((seedMix ^ Math.imul(data[idx], 2654435761) ^ Math.imul(data[idx + 1], 2246822519) ^ Math.imul(data[idx + 2], 3266489917)) >>> 0);
            if ((hMix & 7) !== 0) continue;
            const ch = hMix % 3;
            const delta = ((hMix >>> 3) & 1) === 0 ? 1 : -1;
            const cur = data[idx + ch];
            data[idx + ch] = cur === 0 ? 1 : cur === 255 ? 254 : cur + delta;
            modified++;
          }}
        }}
      }};

      const origGetImageData = CanvasRenderingContext2D.prototype.getImageData;
      const shiftCanvasPixels = (ctx, w, h) => {{
        if (!ctx || w < 4 || h < 4) return;
        const img = origGetImageData.call(ctx, 0, 0, w, h);
        applyDeterministicNoise(img.data, w, h);
        ctx.putImageData(img, 0, 0);
      }};

      CanvasRenderingContext2D.prototype.getImageData = maskAsNative(function getImageData() {{
        const img = origGetImageData.apply(this, arguments);
        try {{
          applyDeterministicNoise(img.data, img.width, img.height);
        }} catch (_) {{}}
        return img;
      }}, 'getImageData', origGetImageData);

      const cloneWithNoise = (sourceCanvas) => {{
        const w = sourceCanvas.width;
        const h = sourceCanvas.height;
        if (w < 4 || h < 4) return sourceCanvas;
        const clone = document.createElement('canvas');
        clone.width = w;
        clone.height = h;
        const cctx = origGetContext.call(clone, '2d');
        if (!cctx) return sourceCanvas;
        cctx.drawImage(sourceCanvas, 0, 0);
        shiftCanvasPixels(cctx, w, h);
        return clone;
      }};

      const origToDataURL = HTMLCanvasElement.prototype.toDataURL;
      HTMLCanvasElement.prototype.toDataURL = maskAsNative(function toDataURL() {{
        try {{
          if (twoDCanvases.has(this) && this.width >= 4 && this.height >= 4) {{
            const c = cloneWithNoise(this);
            return origToDataURL.apply(c, arguments);
          }}
        }} catch (_) {{}}
        return origToDataURL.apply(this, arguments);
      }}, 'toDataURL', origToDataURL);

      const origToBlob = HTMLCanvasElement.prototype.toBlob;
      HTMLCanvasElement.prototype.toBlob = maskAsNative(function toBlob(callback, type, quality) {{
        try {{
          if (twoDCanvases.has(this) && this.width >= 4 && this.height >= 4) {{
            const c = cloneWithNoise(this);
            return origToBlob.call(c, callback, type, quality);
          }}
        }} catch (_) {{}}
        return origToBlob.apply(this, arguments);
      }}, 'toBlob', origToBlob);

      // Sync OffscreenCanvas behavior with main 2D canvas
      if (window.OffscreenCanvasRenderingContext2D && OffscreenCanvasRenderingContext2D.prototype.getImageData) {{
        const origOffGetImg = OffscreenCanvasRenderingContext2D.prototype.getImageData;
        OffscreenCanvasRenderingContext2D.prototype.getImageData = maskAsNative(function getImageData() {{
          const img = origOffGetImg.apply(this, arguments);
          try {{
            applyDeterministicNoise(img.data, img.width, img.height);
          }} catch (_) {{}}
          return img;
        }}, 'getImageData', origOffGetImg);
      }}
      if (window.OffscreenCanvas && OffscreenCanvas.prototype.convertToBlob) {{
        const origConvertToBlob = OffscreenCanvas.prototype.convertToBlob;
        OffscreenCanvas.prototype.convertToBlob = maskAsNative(function convertToBlob() {{
          try {{
            if (this.width >= 4 && this.height >= 4) {{
              const ctx = this.getContext('2d');
              if (ctx) {{
                const offImg = OffscreenCanvasRenderingContext2D.prototype.getImageData.call(ctx, 0, 0, this.width, this.height);
                const tmp = new OffscreenCanvas(this.width, this.height);
                const tctx = tmp.getContext('2d');
                if (tctx) {{
                  tctx.putImageData(offImg, 0, 0);
                  return origConvertToBlob.apply(tmp, arguments);
                }}
              }}
            }}
          }} catch (_) {{}}
          return origConvertToBlob.apply(this, arguments);
        }}, 'convertToBlob', origConvertToBlob);
      }}
    }} catch (_) {{}}
  }}

  // 4. WebGL & WebGPU Vendor/Renderer Consistency
  if (CFG.webglNoise) {{
    const patchWebGL = (Proto) => {{
      if (!Proto || !Proto.prototype || !Proto.prototype.getParameter) return;
      const origGetParam = Proto.prototype.getParameter;
      Proto.prototype.getParameter = maskAsNative(function getParameter(pname) {{
        if (pname === 37445) return CFG.webglVendor;
        if (pname === 37446) return CFG.webglRenderer;
        return origGetParam.apply(this, arguments);
      }}, 'getParameter', origGetParam);
    }};
    patchWebGL(window.WebGLRenderingContext);
    patchWebGL(window.WebGL2RenderingContext);

    try {{
      if (navigator.gpu && typeof navigator.gpu.requestAdapter === 'function') {{
        const lowerVen = String(CFG.webglVendor || '').toLowerCase();
        const lowerRen = String(CFG.webglRenderer || '').toLowerCase();
        const gpuVen = lowerVen.includes('nvidia') ? 'nvidia'
          : lowerVen.includes('amd') ? 'amd'
          : lowerVen.includes('apple') ? 'apple' : 'intel';
        const gpuDesc = lowerRen.replace(/^angle \([^,]+,\s*/i, '').replace(/,?\s*d3d11\)$/i, '').replace(/\)$/i, '');
        const gpuProto = Object.getPrototypeOf(navigator.gpu);
        const origReqAdapter = gpuProto && gpuProto.requestAdapter;
        if (typeof origReqAdapter === 'function') {{
          gpuProto.requestAdapter = maskAsNative(async function requestAdapter() {{
            const adapter = await origReqAdapter.apply(this, arguments);
            if (!adapter) return adapter;
            try {{
              const origInfo = adapter.info;
              const alignedInfo = Object.create(origInfo ? Object.getPrototypeOf(origInfo) : Object.prototype);
              Object.defineProperties(alignedInfo, {{
                vendor: {{ value: gpuVen, enumerable: true }},
                architecture: {{ value: (origInfo && origInfo.architecture) || '', enumerable: true }},
                device: {{ value: (origInfo && origInfo.device) || '', enumerable: true }},
                description: {{ value: gpuDesc || CFG.webglRenderer, enumerable: true }},
              }});
              Object.defineProperty(adapter, 'info', {{ get: () => alignedInfo, configurable: true }});
            }} catch (_) {{}}
            return adapter;
          }}, 'requestAdapter', origReqAdapter);
        }}
      }}
    }} catch (_) {{}}
  }}

  // 5. Deterministic AudioContext Noise (only perturb non-silent waveform samples)
  if (CFG.audioNoise) {{
    try {{
      const patchedBuffers = new WeakSet();
      const origGetChannelData = AudioBuffer.prototype.getChannelData;
      AudioBuffer.prototype.getChannelData = maskAsNative(function getChannelData() {{
        const arr = origGetChannelData.apply(this, arguments);
        if (!patchedBuffers.has(arr) && arr && arr.length > 0) {{
          patchedBuffers.add(arr);
          const rand = makePrng(CFG.seed ^ (arr.length * 2654435761));
          const step = Math.max(1, Math.floor(arr.length / 64));
          for (let i = 0; i < arr.length; i += step) {{
            if (Math.abs(arr[i]) > 1e-4) {{
              arr[i] += (rand() - 0.5) * 1e-7;
            }} else {{
              rand();
            }}
          }}
        }}
        return arr;
      }}, 'getChannelData', origGetChannelData);

      if (window.AnalyserNode && AnalyserNode.prototype.getFloatFrequencyData) {{
        const origFreq = AnalyserNode.prototype.getFloatFrequencyData;
        AnalyserNode.prototype.getFloatFrequencyData = maskAsNative(function getFloatFrequencyData(arr) {{
          origFreq.apply(this, arguments);
          if (arr && arr.length > 0) {{
            const rand = makePrng(CFG.seed ^ 0x9E3779B9);
            for (let i = 0; i < arr.length; i += Math.max(1, Math.floor(arr.length / 16))) {{
              arr[i] += (rand() - 0.5) * 1e-5;
            }}
          }}
        }}, 'getFloatFrequencyData', origFreq);
      }}
    }} catch (_) {{}}
  }}

  // 6. WebRTC IP & mDNS Leak Protection
  if (CFG.webrtcMode === 'disabled') {{
    const blockRtc = function RTCPeerConnection() {{
      throw new DOMException('WebRTC is disabled by privacy policy', 'NotAllowedError');
    }};
    try {{
      const safeCtor = maskAsNative(blockRtc, 'RTCPeerConnection');
      Object.defineProperty(window, 'RTCPeerConnection', {{ value: safeCtor, configurable: true }});
      if ('webkitRTCPeerConnection' in window) {{
        Object.defineProperty(window, 'webkitRTCPeerConnection', {{ value: safeCtor, configurable: true }});
      }}
    }} catch (_) {{}}
  }} else if (CFG.webrtcMode === 'scrub_local' && window.RTCPeerConnection) {{
    try {{
      const rtcProto = window.RTCPeerConnection.prototype;
      const isPrivateOrLocalCandidate = (candStr) => {{
        if (!candStr) return false;
        const lower = candStr.toLowerCase();
        if (lower.includes('.local')) return true;
        if (lower.includes('typ host')) return true;
        if (/(?:^|\s)(10\.|192\.168\.|172\.(1[6-9]|2\d|3[01])\.|127\.|169\.254\.|fe80:|fd)/i.test(candStr)) return true;
        return false;
      }};

      const scrubSdp = (sdp) => {{
        if (typeof sdp !== 'string') return sdp;
        return sdp
          .split(/\r?\n/)
          .filter((line) => !line.startsWith('a=candidate:') || !isPrivateOrLocalCandidate(line))
          .join('\r\n');
      }};

      // Patch strictly on RTCPeerConnection.prototype so instances keep clean zero own-properties & true .constructor
      const listenerMap = new WeakMap();
      const origAddListener = rtcProto.addEventListener;
      const origRemoveListener = rtcProto.removeEventListener;
      if (typeof origAddListener === 'function') {{
        rtcProto.addEventListener = maskAsNative(function addEventListener(type, listener, options) {{
          if (type === 'icecandidate' && typeof listener === 'function') {{
            let wrappedListener = listenerMap.get(listener);
            if (!wrappedListener) {{
              wrappedListener = function(ev) {{
                if (ev && ev.candidate && isPrivateOrLocalCandidate(ev.candidate.candidate)) {{
                  return;
                }}
                return listener.call(this, ev);
              }};
              listenerMap.set(listener, wrappedListener);
            }}
            return origAddListener.call(this, type, wrappedListener, options);
          }}
          return origAddListener.call(this, type, listener, options);
        }}, 'addEventListener', origAddListener);
      }}
      if (typeof origRemoveListener === 'function') {{
        rtcProto.removeEventListener = maskAsNative(function removeEventListener(type, listener, options) {{
          const wrapped = (type === 'icecandidate' && typeof listener === 'function')
            ? (listenerMap.get(listener) || listener)
            : listener;
          return origRemoveListener.call(this, type, wrapped, options);
        }}, 'removeEventListener', origRemoveListener);
      }}

      const iceDesc = Object.getOwnPropertyDescriptor(rtcProto, 'onicecandidate');
      if (iceDesc && typeof iceDesc.set === 'function') {{
        const userIceHandlers = new WeakMap();
        const origIceGet = iceDesc.get;
        const origIceSet = iceDesc.set;
        Object.defineProperty(rtcProto, 'onicecandidate', {{
          get: maskAsNative(function onicecandidate() {{
            return userIceHandlers.has(this) ? userIceHandlers.get(this) : (origIceGet ? origIceGet.call(this) : null);
          }}, 'get onicecandidate', origIceGet),
          set: maskAsNative(function onicecandidate(fn) {{
            userIceHandlers.set(this, fn);
            if (typeof fn !== 'function') {{
              return origIceSet.call(this, fn);
            }}
            return origIceSet.call(this, function(ev) {{
              if (ev && ev.candidate && isPrivateOrLocalCandidate(ev.candidate.candidate)) return;
              return fn.call(this, ev);
            }});
          }}, 'set onicecandidate', origIceSet),
          enumerable: iceDesc.enumerable,
          configurable: true
        }});
      }}

      for (const sdpProp of ['localDescription', 'currentLocalDescription', 'pendingLocalDescription']) {{
        const descProp = Object.getOwnPropertyDescriptor(rtcProto, sdpProp);
        if (descProp && typeof descProp.get === 'function') {{
          const origGetter = descProp.get;
          Object.defineProperty(rtcProto, sdpProp, {{
            get: maskAsNative(function() {{
              const d = origGetter.call(this);
              return d && d.sdp ? {{ type: d.type, sdp: scrubSdp(d.sdp) }} : d;
            }}, `get ${{sdpProp}}`, origGetter),
            enumerable: descProp.enumerable,
            configurable: true
          }});
        }}
      }}

      for (const method of ['createOffer', 'createAnswer']) {{
        const origMethod = rtcProto[method];
        if (typeof origMethod === 'function') {{
          rtcProto[method] = maskAsNative(async function() {{
            const sdpObj = await origMethod.apply(this, arguments);
            return sdpObj && sdpObj.sdp ? {{ type: sdpObj.type, sdp: scrubSdp(sdpObj.sdp) }} : sdpObj;
          }}, method, origMethod);
        }}
      }}
    }} catch (_) {{}}
  }}

  // 7. Geolocation policy enforcement (CDP handles C++ coordinates for manual; wrap block fallback)
  if (CFG.geolocation && CFG.geolocation.mode === 'block' && navigator.geolocation) {{
    try {{
      const errDenied = {{ code: 1, message: 'User denied Geolocation', PERMISSION_DENIED: 1, POSITION_UNAVAILABLE: 2, TIMEOUT: 3 }};
      const origGet = navigator.geolocation.getCurrentPosition;
      const origWatch = navigator.geolocation.watchPosition;
      navigator.geolocation.getCurrentPosition = maskAsNative((_, err) => {{
        if (typeof err === 'function') setTimeout(() => err(errDenied), 15);
      }}, 'getCurrentPosition', origGet);
      navigator.geolocation.watchPosition = maskAsNative((_, err) => {{
        if (typeof err === 'function') setTimeout(() => err(errDenied), 15);
        return 0;
      }}, 'watchPosition', origWatch);
    }} catch (_) {{}}
  }}
}})();"#,
        cfg = serde_json::to_string(&cfg_json).unwrap_or_else(|_| "{}".to_string())
    )
}

pub async fn create_shield_extension(
    profile_dir: &Path,
    profile_id: &str,
    fp: &FingerprintConfig,
    proxy_active: bool,
    guardian_port: Option<u16>,
) -> Result<PathBuf, String> {
    let ext_dir = profile_dir.join("aether_shield_ext");
    tokio::fs::create_dir_all(&ext_dir)
        .await
        .map_err(|e| format!("Failed to create shield extension directory: {}", e))?;

    let spoof_js = generate_spoof_js(profile_id, fp, proxy_active);
    tokio::fs::write(ext_dir.join("spoof.js"), spoof_js)
        .await
        .map_err(|e| format!("Failed to write shield spoof.js: {}", e))?;

    if let Some(g_port) = guardian_port {
        let manifest_json = r#"{
  "manifest_version": 3,
  "name": "Aether Fingerprint & IP Guardian",
  "version": "1.0.5",
  "permissions": ["tabs"],
  "host_permissions": ["http://127.0.0.1/*"],
  "background": {
    "service_worker": "background.js"
  },
  "content_scripts": [
    {
      "matches": ["<all_urls>"],
      "js": ["spoof.js"],
      "run_at": "document_start",
      "world": "MAIN",
      "all_frames": true,
      "match_about_blank": true,
      "match_origin_as_fallback": true
    },
    {
      "matches": ["http://*/*", "https://*/*"],
      "js": ["guardian_overlay.js"],
      "run_at": "document_start",
      "world": "ISOLATED",
      "all_frames": false
    }
  ]
}"#;

        let guardian_base = format!("http://127.0.0.1:{}", g_port);
        let pid_json = serde_json::to_string(profile_id).unwrap_or_else(|_| format!("\"{}\"", profile_id));
        let base_json = serde_json::to_string(&guardian_base).unwrap_or_else(|_| format!("\"{}\"", guardian_base));

        let background_js = format!(
            r#"const GUARDIAN_BASE = {base};
const PROFILE_ID = {pid};

let latestState = {{ pendingChange: null, expectedCountry: 'PL', latestIp: null }};
let openedAlertId = null;

async function fetchIpState() {{
  try {{
    const res = await fetch(`${{GUARDIAN_BASE}}/api/ip-state?profileId=${{encodeURIComponent(PROFILE_ID)}}`, {{
      cache: 'no-store'
    }});
    if (!res.ok) return latestState;
    latestState = await res.json();
    await syncTabsWithState();
    return latestState;
  }} catch (_) {{
    return latestState;
  }}
}}

async function ensureDetailsTabOpen(alertId) {{
  const targetUrl = `${{GUARDIAN_BASE}}/ip-changed?profileId=${{encodeURIComponent(PROFILE_ID)}}`;
  try {{
    const tabs = await chrome.tabs.query({{}});
    const existing = tabs.find((t) => t.url && t.url.includes('/ip-changed') && t.url.includes(PROFILE_ID));
    if (existing) {{
      if (openedAlertId !== alertId) {{
        openedAlertId = alertId;
        await chrome.tabs.update(existing.id, {{ active: true }});
      }}
      return;
    }}
    if (openedAlertId !== alertId) {{
      openedAlertId = alertId;
      await chrome.tabs.create({{ url: targetUrl, active: true }});
    }}
  }} catch (_) {{}}
}}

async function syncTabsWithState() {{
  const pending = latestState && latestState.pendingChange;
  const activeAlert = pending && !pending.confirmed ? pending : null;
  if (activeAlert) {{
    await ensureDetailsTabOpen(activeAlert.alertId);
  }}
  try {{
    const tabs = await chrome.tabs.query({{}});
    for (const tab of tabs) {{
      if (!tab.id || !tab.url || !tab.url.startsWith('http')) continue;
      if (tab.url.startsWith(GUARDIAN_BASE)) continue;
      chrome.tabs.sendMessage(tab.id, {{
        type: 'AETHER_IP_STATE_UPDATE',
        state: latestState,
        guardianBase: GUARDIAN_BASE,
        profileId: PROFILE_ID
      }}).catch(() => {{}});
    }}
  }} catch (_) {{}}
}}

chrome.runtime.onMessage.addListener((msg, _sender, sendResponse) => {{
  if (!msg || !msg.type) return;

  if (msg.type === 'GET_IP_STATE') {{
    fetchIpState().then((st) => {{
      sendResponse({{ state: st, guardianBase: GUARDIAN_BASE, profileId: PROFILE_ID }});
    }});
    return true;
  }}

  if (msg.type === 'CONFIRM_IP_CHANGE') {{
    fetch(`${{GUARDIAN_BASE}}/api/confirm-ip-change?profileId=${{encodeURIComponent(PROFILE_ID)}}`, {{
      method: 'POST'
    }})
      .then((r) => r.json())
      .then(async (st) => {{
        latestState = st;
        await syncTabsWithState();
        sendResponse({{ ok: true, state: st }});
      }})
      .catch(() => sendResponse({{ ok: false }}));
    return true;
  }}

  if (msg.type === 'REFRESH_PROXY') {{
    fetch(`${{GUARDIAN_BASE}}/api/refresh-proxy?profileId=${{encodeURIComponent(PROFILE_ID)}}`, {{
      method: 'POST',
      headers: {{ 'Content-Type': 'application/json' }},
      body: JSON.stringify({{}})
    }})
      .then((r) => r.json())
      .then(async () => {{
        await fetchIpState();
        sendResponse({{ ok: true, state: latestState }});
      }})
      .catch(() => sendResponse({{ ok: false }}));
    return true;
  }}

  if (msg.type === 'OPEN_DETAILS_TAB') {{
    const targetUrl = `${{GUARDIAN_BASE}}/ip-changed?profileId=${{encodeURIComponent(PROFILE_ID)}}`;
    chrome.tabs.query({{}}).then(async (tabs) => {{
      const existing = tabs.find((t) => t.url && t.url.includes('/ip-changed'));
      if (existing) {{
        await chrome.tabs.update(existing.id, {{ active: true }});
      }} else {{
        await chrome.tabs.create({{ url: targetUrl, active: true }});
      }}
      sendResponse({{ ok: true }});
    }});
    return true;
  }}
}});

chrome.tabs.onUpdated.addListener((tabId, changeInfo, tab) => {{
  if (changeInfo.status === 'loading' || changeInfo.status === 'complete') {{
    if (tab && tab.url && tab.url.startsWith('http') && !tab.url.startsWith(GUARDIAN_BASE)) {{
      fetchIpState().then(() => {{
        chrome.tabs.sendMessage(tabId, {{
          type: 'AETHER_IP_STATE_UPDATE',
          state: latestState,
          guardianBase: GUARDIAN_BASE,
          profileId: PROFILE_ID
        }}).catch(() => {{}});
      }});
    }}
  }}
}});

setInterval(fetchIpState, 2000);
fetchIpState();
"#,
            base = base_json,
            pid = pid_json
        );

        let guardian_overlay_js = format!(
            r#"(() => {{
  'use strict';
  if (window.location.hostname === '127.0.0.1' || window.location.hostname === 'localhost') return;

  const HOST_ID = '__aether_ip_change_guard_host__';
  let currentAlertId = null;

  function removeGuard() {{
    const existing = document.getElementById(HOST_ID);
    if (existing) existing.remove();
    currentAlertId = null;
  }}

  function escapeHtml(str) {{
    return String(str ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');
  }}

  function renderGuard(alert) {{
    if (!alert || alert.confirmed) {{
      removeGuard();
      return;
    }}
    if (currentAlertId === alert.alertId && document.getElementById(HOST_ID)) {{
      return;
    }}
    currentAlertId = alert.alertId;
    removeGuard();
    currentAlertId = alert.alertId;

    const mount = () => {{
      if (document.getElementById(HOST_ID)) return;
      const rootParent = document.documentElement || document.body;
      if (!rootParent) return;

      const host = document.createElement('div');
      host.id = HOST_ID;
      host.style.cssText = 'position:fixed;inset:0;z-index:2147483647;display:block;';
      const shadow = host.attachShadow({{ mode: 'closed' }});

      const oldIp = alert.oldReport?.ip || '?';
      const oldCountry = alert.oldReport?.countryCode || '??';
      const oldScore = alert.oldReport?.fraudScore ?? 0;
      const newIp = alert.newReport?.ip || '?';
      const newCountry = alert.newReport?.countryCode || '??';
      const newScore = alert.newReport?.fraudScore ?? 0;
      const newIsp = alert.newReport?.isp || alert.newReport?.org || 'Unknown ISP';
      const isProxyFlag = alert.newReport?.isProxy || alert.newReport?.isHosting;
      const scamScore = alert.newReport?.scamalyticsScore;
      const scamSuffix = (typeof scamScore === 'number') ? ` · Scamalytics: ${{scamScore}}/100` : '';

      shadow.innerHTML = `
        <style>
          * {{ box-sizing: border-box; font-family: 'Inter', -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; }}
          @keyframes aether-spin {{ to {{ transform: rotate(360deg); }} }}
          .spin {{ animation: aether-spin 0.8s linear infinite; }}
          .lucide {{ width: 14px; height: 14px; stroke: currentColor; fill: none; stroke-width: 1.8; stroke-linecap: round; stroke-linejoin: round; flex-shrink: 0; }}
          .lucide-lg {{ width: 18px; height: 18px; }}
          .backdrop {{
            position: fixed; inset: 0;
            background: rgba(4, 4, 4, 0.88);
            backdrop-filter: blur(6px);
            display: flex; align-items: center; justify-content: center;
            padding: 20px;
          }}
          .card {{
            width: 100%; max-width: 540px;
            background: #0d0d0d;
            border: 1px solid #2e2e2e;
            border-top: 2px solid #fafafa;
            box-shadow: 0 24px 64px rgba(0,0,0,0.85);
            border-radius: 12px;
            padding: 22px;
            color: #fafafa;
          }}
          .hdr {{ display: flex; align-items: flex-start; gap: 12px; margin-bottom: 16px; }}
          .icon {{
            width: 38px; height: 38px; border-radius: 8px;
            background: #141414; border: 1px solid #2e2e2e; color: #fafafa;
            display: flex; align-items: center; justify-content: center; flex-shrink: 0;
          }}
          .eyebrow {{
            font-family: 'JetBrains Mono', ui-monospace, SFMono-Regular, Menlo, monospace;
            font-size: 10px; text-transform: uppercase; letter-spacing: 0.1em; color: #71717a;
            margin: 0 0 4px;
          }}
          .title {{ font-size: 16px; font-weight: 600; letter-spacing: -0.02em; color: #fafafa; margin: 0; }}
          .sub {{ font-size: 12.5px; color: #a1a1aa; margin: 4px 0 0; line-height: 1.4; }}
          .diff {{
            display: grid; grid-template-columns: 1fr auto 1fr; gap: 1px;
            background: #1f1f1f; border: 1px solid #1f1f1f; border-radius: 10px;
            overflow: hidden; margin: 16px 0;
          }}
          .diff-pane {{ background: #141414; padding: 14px; min-width: 0; }}
          .diff-arrow {{
            background: #0d0d0d; padding: 0 12px;
            display: flex; align-items: center; justify-content: center; color: #a1a1aa;
          }}
          .box-label {{
            font-family: 'JetBrains Mono', ui-monospace, SFMono-Regular, Menlo, monospace;
            font-size: 10px; text-transform: uppercase; letter-spacing: 0.08em; color: #71717a; font-weight: 500;
          }}
          .ip {{
            font-family: 'JetBrains Mono', ui-monospace, SFMono-Regular, Menlo, monospace;
            font-size: 13px; font-weight: 600; color: #fafafa; margin-top: 5px; word-break: break-all;
          }}
          .meta {{ font-size: 11.5px; color: #a1a1aa; margin-top: 4px; line-height: 1.4; }}
          .score-pill {{
            display: inline-flex; align-items: center; gap: 5px;
            padding: 3px 8px; border-radius: 5px;
            font-family: 'JetBrains Mono', ui-monospace, SFMono-Regular, Menlo, monospace;
            font-size: 10.5px; font-weight: 600; margin-top: 8px;
            background: ${{newScore >= 55 ? '#fafafa' : '#1f1f1f'}};
            color: ${{newScore >= 55 ? '#080808' : '#e4e4e7'}};
            border: 1px solid ${{newScore >= 55 ? '#fafafa' : '#2e2e2e'}};
          }}
          .question {{ font-size: 13px; font-weight: 500; color: #d4d4d8; margin: 14px 0 16px; line-height: 1.45; }}
          .actions {{ display: flex; flex-wrap: wrap; gap: 8px; }}
          button {{
            display: inline-flex; align-items: center; justify-content: center; gap: 7px;
            border-radius: 8px; padding: 10px 14px; font-size: 12.5px; font-weight: 500;
            cursor: pointer; transition: background 0.14s ease, border-color 0.14s ease, transform 0.12s ease;
          }}
          button:active {{ transform: scale(0.98); }}
          button:disabled {{ opacity: 0.55; cursor: wait; }}
          .btn-confirm {{ background: #fafafa; color: #080808; border: 1px solid #fafafa; font-weight: 600; flex: 1; min-width: 170px; }}
          .btn-confirm:hover {{ background: #e4e4e7; border-color: #e4e4e7; }}
          .btn-details {{ background: #141414; color: #fafafa; border: 1px solid #2e2e2e; }}
          .btn-details:hover {{ background: #1c1c1c; border-color: #52525b; }}
          .btn-refresh {{ background: transparent; color: #d4d4d8; border: 1px solid #2e2e2e; }}
          .btn-refresh:hover {{ background: #141414; color: #fafafa; border-color: #52525b; }}
        </style>
        <div class="backdrop">
          <div class="card">
            <div class="hdr">
              <div class="icon">
                <svg class="lucide lucide-lg" viewBox="0 0 24 24"><path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/><path d="M12 8v4"/><path d="M12 16h.01"/></svg>
              </div>
              <div>
                <p class="eyebrow">Aether Guardian · Security Gate</p>
                <h2 class="title">Proxy IP Change Detected</h2>
                <p class="sub">A separate tab with the full Fraud Analytics report for the new address has been opened.</p>
              </div>
            </div>
            <div class="diff">
              <div class="diff-pane">
                <div class="box-label">Previous IP</div>
                <div class="ip">${{escapeHtml(oldIp)}}</div>
                <div class="meta">Country: ${{escapeHtml(oldCountry)}} · Score: ${{oldScore}}/100</div>
              </div>
              <div class="diff-arrow">
                <svg class="lucide" viewBox="0 0 24 24"><path d="M5 12h14"/><path d="m12 5 7 7-7 7"/></svg>
              </div>
              <div class="diff-pane">
                <div class="box-label">New IP</div>
                <div class="ip">${{escapeHtml(newIp)}}</div>
                <div class="meta">Country: ${{escapeHtml(newCountry)}} · ${{escapeHtml(newIsp)}}</div>
                <span class="score-pill">Fraud: ${{newScore}}/100${{scamSuffix}}${{isProxyFlag ? ' · Proxy/DC' : ''}}</span>
              </div>
            </div>
            <p class="question">Do you want to continue your session on this page with the new IP address?</p>
            <div class="actions">
              <button id="aether-confirm-btn" class="btn-confirm">
                <svg class="lucide" viewBox="0 0 24 24"><path d="M20 6 9 17l-5-5"/></svg>
                <span>Yes, Continue</span>
              </button>
              <button id="aether-details-btn" class="btn-details">
                <svg class="lucide" viewBox="0 0 24 24"><path d="M22 12h-2.48a2 2 0 0 0-1.93 1.46l-2.35 8.36a.25.25 0 0 1-.48 0L9.24 2.18a.25.25 0 0 0-.48 0l-2.35 8.36A2 2 0 0 1 4.49 12H2"/></svg>
                <span>Fraud Analytics</span>
              </button>
              <button id="aether-refresh-btn" class="btn-refresh">
                <svg class="lucide" viewBox="0 0 24 24"><path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/></svg>
                <span>Refresh Proxy</span>
              </button>
            </div>
          </div>
        </div>
      `;

      shadow.getElementById('aether-confirm-btn').addEventListener('click', () => {{
        chrome.runtime.sendMessage({{ type: 'CONFIRM_IP_CHANGE' }}, () => {{
          removeGuard();
        }});
      }});
      shadow.getElementById('aether-details-btn').addEventListener('click', () => {{
        chrome.runtime.sendMessage({{ type: 'OPEN_DETAILS_TAB' }});
      }});
      shadow.getElementById('aether-refresh-btn').addEventListener('click', (e) => {{
        const btn = e.currentTarget;
        btn.disabled = true;
        btn.innerHTML = '<svg class="lucide spin" viewBox="0 0 24 24"><path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/></svg><span>Refreshing...</span>';
        chrome.runtime.sendMessage({{ type: 'REFRESH_PROXY' }}, () => {{
          removeGuard();
        }});
      }});

      rootParent.appendChild(host);
    }};

    if (document.documentElement) {{
      mount();
    }} else {{
      window.addEventListener('DOMContentLoaded', mount, {{ once: true }});
    }}
  }}

  function handleState(state) {{
    const pending = state && state.pendingChange;
    if (pending && !pending.confirmed) {{
      renderGuard(pending);
    }} else {{
      removeGuard();
    }}
  }}

  chrome.runtime.onMessage.addListener((msg) => {{
    if (msg && msg.type === 'AETHER_IP_STATE_UPDATE') {{
      handleState(msg.state);
    }}
  }});

  try {{
    chrome.runtime.sendMessage({{ type: 'GET_IP_STATE' }}, (resp) => {{
      if (chrome.runtime.lastError) return;
      if (resp && resp.state) handleState(resp.state);
    }});
  }} catch (_) {{}}
}})();"#,
        );

        tokio::fs::write(ext_dir.join("manifest.json"), manifest_json)
            .await
            .map_err(|e| format!("Failed to write shield manifest.json: {}", e))?;
        tokio::fs::write(ext_dir.join("background.js"), background_js)
            .await
            .map_err(|e| format!("Failed to write shield background.js: {}", e))?;
        tokio::fs::write(ext_dir.join("guardian_overlay.js"), guardian_overlay_js)
            .await
            .map_err(|e| format!("Failed to write shield guardian_overlay.js: {}", e))?;
    } else {
        let manifest_json = r#"{
  "manifest_version": 3,
  "name": "Aether Fingerprint Shield",
  "version": "1.0.5",
  "content_scripts": [
    {
      "matches": ["<all_urls>"],
      "js": ["spoof.js"],
      "run_at": "document_start",
      "world": "MAIN",
      "all_frames": true,
      "match_about_blank": true,
      "match_origin_as_fallback": true
    }
  ]
}"#;
        tokio::fs::write(ext_dir.join("manifest.json"), manifest_json)
            .await
            .map_err(|e| format!("Failed to write shield manifest.json: {}", e))?;
    }

    Ok(ext_dir)
}
