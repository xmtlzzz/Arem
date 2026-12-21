/* Arem static site · interactions.
   Theme, language, scroll-spy, playground menu, benchmarks, bento tools. */
(function () {
  "use strict";

  let DATA = window.AREM_I18N || null;
  const root = document.documentElement;
  const $ = (selector, context = document) => context.querySelector(selector);
  const $$ = (selector, context = document) => Array.from(context.querySelectorAll(selector));
  const reducedMotion = window.matchMedia ? window.matchMedia("(prefers-reduced-motion: reduce)") : { matches: false, addEventListener: null };

  const storage = {
    get(key) {
      try { return localStorage.getItem(key); } catch (error) { return null; }
    },
    set(key, value) {
      try { localStorage.setItem(key, value); } catch (error) { /* storage may be unavailable */ }
    }
  };

  const state = {
    lang: "en",
    themePref: "auto",
    accent: null,
    view: "playground",
    navOpen: false,
    callout: 0,
    inspector: 0,
    tomlTab: "hide",
    scenario: "full",
    replaying: false,
    demo: {
      target: "main",
      scene: "auto",
      bypass: false,
      open: true,
      query: "",
      menuRows: [],
      classicRows: [],
      openSubmenu: null,
      pendingSearchFocus: false,
      toastTimer: 0
    }
  };

  const STUDIO_CALLOUTS = [
    { left: "15.2%", top: "39%", width: "36.5%", height: "43%", number: "01", body: "studio.callout1.body" },
    { left: "57.1%", top: "27.5%", width: "31.8%", height: "58.5%", number: "02", body: "studio.callout2.body" },
    { left: "2.2%", top: "30%", width: "11.4%", height: "30%", number: "03", body: "studio.callout3.body" }
  ];

  const INSPECTOR_ROWS = [
    { rule: "#1", body: "architecture.inspector.detail1" },
    { rule: "RAW", body: "architecture.inspector.detail2" },
    { rule: "#2", body: "architecture.inspector.detail3" }
  ];

  const QUICK_ACTIONS = [
    { action: "cut", icon: "cut" },
    { action: "copy", icon: "copy" },
    { action: "paste", icon: "paste" },
    { action: "rename", icon: "pen" },
    { action: "delete", icon: "trash" },
    { action: "properties", icon: "info" }
  ];

  const TARGETS = {
    main: {
      nameKey: "demo.target.main",
      path: "C:\\Users\\Alex\\Projects\\Arem\\src\\main.rs",
      icon: "code",
      renderer: "runtime"
    },
    notes: {
      nameKey: "demo.target.notes",
      path: "C:\\Users\\Alex\\Desktop\\notes.txt",
      icon: "file",
      renderer: "runtime"
    },
    projects: {
      nameKey: "demo.target.projects",
      path: "C:\\Users\\Alex\\Projects",
      icon: "folder",
      renderer: "runtime"
    },
    blank: {
      nameKey: "demo.target.blank",
      path: "C:\\Users\\Alex\\Projects",
      icon: "folder",
      renderer: "runtime"
    },
    taskbar: {
      nameKey: "demo.target.taskbar",
      path: "Shell_TrayWnd",
      icon: "windows",
      renderer: "runtime"
    }
  };

  const TARGET_ALIASES = {
    "main.rs": "main",
    notes: "notes",
    "notes.txt": "notes",
    projects: "projects",
    blank: "blank",
    taskbar: "taskbar"
  };

  const TERMINAL_COMMANDS = [
    "git clone https://github.com/xmtlzzz/Arem.git",
    "cd Arem",
    "cargo build --locked --workspace",
    ".\\target\\debug\\arem-app.exe --preview-popup",
    ".\\Update-Arem.ps1 -VerifyOnly"
  ].join("\n");

  /* ---------------------------------------------------------------------- */
  /* i18n                                                                   */
  /* ---------------------------------------------------------------------- */

  const VERSION = $(".brand-version").textContent.trim();

  function t(key, vars) {
    const dictionary = DATA[state.lang] || DATA.en;
    let value = dictionary[key];
    if (value == null) value = DATA.en[key];
    if (value == null) return key;
    value = value.replace("{version}", VERSION);
    if (vars) {
      Object.keys(vars).forEach(function (name) {
        value = value.split("{" + name + "}").join(String(vars[name]));
      });
    }
    return value;
  }

  function escapeHtml(value) {
    return String(value)
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;")
      .replace(/'/g, "&#39;");
  }

  function icon(name, className) {
    return '<svg class="icon' + (className ? " " + className : "") + '" aria-hidden="true"><use href="#i-' + escapeHtml(name) + '"></use></svg>';
  }

  function detectLanguage() {
    let queryLang = null;
    try {
      queryLang = new URLSearchParams(window.location.search).get("lang");
    } catch (error) { /* no query support */ }
    if (queryLang === "zh" || queryLang === "en") {
      storage.set("arem-lang", queryLang);
      return queryLang;
    }
    const stored = storage.get("arem-lang");
    if (stored === "zh" || stored === "en") return stored;
    const browserLanguage = (navigator.language || "").toLowerCase();
    return browserLanguage.indexOf("zh") === 0 ? "zh" : "en";
  }

  function applyStaticTranslations() {
    root.lang = state.lang === "zh" ? "zh-CN" : "en-US";
    root.setAttribute("data-lang", state.lang);
    document.title = t("meta.title");

    const metaDescription = $('meta[name="description"]');
    if (metaDescription) metaDescription.setAttribute("content", t("meta.description"));
    const ogTitle = $('meta[property="og:title"]');
    if (ogTitle) ogTitle.setAttribute("content", t("meta.title"));
    const ogDescription = $('meta[property="og:description"]');
    if (ogDescription) ogDescription.setAttribute("content", t("meta.description"));
    const twitterTitle = $('meta[name="twitter:title"]');
    if (twitterTitle) twitterTitle.setAttribute("content", t("meta.title"));
    const twitterDescription = $('meta[name="twitter:description"]');
    if (twitterDescription) twitterDescription.setAttribute("content", t("meta.description"));

    $$("[data-i18n]").forEach(function (element) {
      const value = t(element.getAttribute("data-i18n"));
      if (/<[a-z][\s\S]*>/i.test(value)) element.innerHTML = value;
      else element.textContent = value;
    });

    $$("[data-i18n-html]").forEach(function (element) {
      element.innerHTML = t(element.getAttribute("data-i18n-html"));
    });

    $$("[data-i18n-aria-label]").forEach(function (element) {
      element.setAttribute("aria-label", t(element.getAttribute("data-i18n-aria-label")));
    });

    $$("[data-i18n-title]").forEach(function (element) {
      element.setAttribute("title", t(element.getAttribute("data-i18n-title")));
    });

    $$("[data-i18n-alt]").forEach(function (element) {
      element.setAttribute("alt", t(element.getAttribute("data-i18n-alt")));
    });

    $$("[data-i18n-placeholder]").forEach(function (element) {
      element.setAttribute("placeholder", t(element.getAttribute("data-i18n-placeholder")));
    });

    const langToggle = $("[data-lang-toggle]");
    if (langToggle) {
      langToggle.setAttribute("aria-label", t(state.lang === "zh" ? "a11y.lang.toEn" : "a11y.lang.toZh"));
      langToggle.setAttribute("title", t(state.lang === "zh" ? "a11y.lang.toEn" : "a11y.lang.toZh"));
    }

    updateThemeButton();
    updateNavToggleLabel();
    updateDemoAriaLabels();
    updateCopyLabels();
    updateReplayButton();
    renderStudioImage();
  }

  function refreshDynamicContent() {
    renderStudioCaption();
    renderInspector();
    renderToml();
    if (state.demo.open) renderDemoMenu();
    else updateRendererPill();
    updateTargetVisuals();
    updateSceneVisuals();
    updateBypassVisuals();
    updateDemoAriaLabels();
    updateCopyLabels();
    updateReplayButton();
    syncAccentUI();
  }

  function setLanguage(language, shouldPersist) {
    if (language !== "zh" && language !== "en") return;
    state.lang = language;
    if (shouldPersist !== false) storage.set("arem-lang", language);
    applyStaticTranslations();
    refreshDynamicContent();
    hideToast();
  }

  /* ---------------------------------------------------------------------- */
  /* Theme + accent                                                         */
  /* ---------------------------------------------------------------------- */

  function detectThemePreference() {
    const stored = storage.get("arem-theme");
    if (stored === "auto" || stored === "dark" || stored === "light") return stored;
    const attribute = root.getAttribute("data-theme-pref");
    if (attribute === "dark" || attribute === "light" || attribute === "auto") return attribute;
    return "auto";
  }

  function preferenceIsDark(preference) {
    if (preference === "dark") return true;
    if (preference === "light") return false;
    return !(window.matchMedia && window.matchMedia("(prefers-color-scheme: light)").matches);
  }

  function updateThemeButton() {
    const label = $("[data-theme-label]");
    if (label) label.textContent = t("theme." + state.themePref);
    const button = $("[data-theme-toggle]");
    if (button) {
      button.setAttribute("aria-label", t("theme.aria." + state.themePref));
      button.setAttribute("title", t("theme.aria." + state.themePref));
    }
  }

  function applyTheme(shouldPersist) {
    const isDark = preferenceIsDark(state.themePref);
    root.setAttribute("data-theme", isDark ? "dark" : "light");
    root.setAttribute("data-theme-pref", state.themePref);

    const themeColor = $('meta[name="theme-color"]');
    if (themeColor) themeColor.setAttribute("content", isDark ? "#0a0b0d" : "#eef1f6");

    if (shouldPersist) storage.set("arem-theme", state.themePref);
    updateThemeButton();

    if (state.accent) applyAccentState(state.accent, false);
    else syncAccentUI();
  }

  function cycleTheme() {
    const order = ["auto", "dark", "light"];
    const current = order.indexOf(state.themePref);
    state.themePref = order[(current + 1) % order.length];
    applyTheme(true);
  }

  function hexToRgb(hex) {
    const match = /^#?([a-f\d]{2})([a-f\d]{2})([a-f\d]{2})$/i.exec(hex || "");
    if (!match) return { r: 76, g: 194, b: 255 };
    return { r: parseInt(match[1], 16), g: parseInt(match[2], 16), b: parseInt(match[3], 16) };
  }

  function rgbToHex(rgb) {
    return "#" + [rgb.r, rgb.g, rgb.b].map(function (channel) {
      return Math.max(0, Math.min(255, Math.round(channel))).toString(16).padStart(2, "0");
    }).join("");
  }

  function mixColors(first, second, amount) {
    const a = hexToRgb(first);
    const b = hexToRgb(second);
    return rgbToHex({
      r: a.r + (b.r - a.r) * amount,
      g: a.g + (b.g - a.g) * amount,
      b: a.b + (b.b - a.b) * amount
    });
  }

  function channelLuminance(channel) {
    const value = channel / 255;
    return value <= 0.03928 ? value / 12.92 : Math.pow((value + 0.055) / 1.055, 2.4);
  }

  function contrastRatio(first, second) {
    const a = hexToRgb(first);
    const b = hexToRgb(second);
    const lightA = 0.2126 * channelLuminance(a.r) + 0.7152 * channelLuminance(a.g) + 0.0722 * channelLuminance(a.b);
    const lightB = 0.2126 * channelLuminance(b.r) + 0.7152 * channelLuminance(b.g) + 0.0722 * channelLuminance(b.b);
    return (Math.max(lightA, lightB) + 0.05) / (Math.min(lightA, lightB) + 0.05);
  }

  function applyAccentState(hex, shouldPersist) {
    const normalized = /^#[0-9a-f]{6}$/i.test(hex) ? hex.toLowerCase() : "#4cc2ff";
    const darkTheme = root.getAttribute("data-theme") === "dark";
    const rgb = hexToRgb(normalized);
    const onAccent = contrastRatio(normalized, "#06131c") >= contrastRatio(normalized, "#ffffff") ? "#06131c" : "#ffffff";
    const hover = mixColors(normalized, darkTheme ? "#ffffff" : "#000000", darkTheme ? 0.13 : 0.13);
    const accentText = darkTheme ? mixColors(normalized, "#ffffff", 0.17) : mixColors(normalized, "#000000", 0.23);

    state.accent = normalized;
    if (shouldPersist !== false) storage.set("arem-accent", normalized);

    root.style.setProperty("--accent", normalized);
    root.style.setProperty("--accent-hover", hover);
    root.style.setProperty("--accent-text", accentText);
    root.style.setProperty("--on-accent", onAccent);
    root.style.setProperty("--glow", "rgba(" + rgb.r + ", " + rgb.g + ", " + rgb.b + ", 0.12)");
    root.style.setProperty("--stage-glow", "rgba(" + rgb.r + ", " + rgb.g + ", " + rgb.b + ", 0.22)");
    root.style.setProperty("--series-arem", normalized);
    syncAccentUI();
  }

  function syncAccentUI() {
    const computedAccent = getComputedStyle(root).getPropertyValue("--accent").trim();
    const current = state.accent || computedAccent || "#4cc2ff";
    $$("[data-accent]").forEach(function (button) {
      const selected = button.getAttribute("data-accent").toLowerCase() === current.toLowerCase();
      button.classList.toggle("is-active", selected);
      button.setAttribute("aria-pressed", selected ? "true" : "false");
    });
    const valueLabel = $("[data-accent-value]");
    if (valueLabel) valueLabel.textContent = current.toUpperCase();
  }

  function selectAccent(hex) {
    applyAccentState(hex, true);
  }

  /* ---------------------------------------------------------------------- */
  /* Navigation                                                             */
  /* ---------------------------------------------------------------------- */

  const NAV_SECTIONS = ["demo", "speed", "architecture", "compare", "releases", "faq"];

  function setActiveNav(name) {
    $$("[data-nav]").forEach(function (link) {
      const active = link.getAttribute("data-nav") === name;
      link.classList.toggle("is-active", active);
      if (active) link.setAttribute("aria-current", "location");
      else link.removeAttribute("aria-current");
    });
  }

  function initScrollSpy() {
    setActiveNav("demo");
    const sections = NAV_SECTIONS.map(function (id) { return document.getElementById(id); }).filter(Boolean);
    if (!("IntersectionObserver" in window)) return;

    const visible = new Set();
    const observer = new IntersectionObserver(function (entries) {
      entries.forEach(function (entry) {
        if (entry.isIntersecting) visible.add(entry.target.id);
        else visible.delete(entry.target.id);
      });
      const current = sections.find(function (section) { return visible.has(section.id); });
      if (current) setActiveNav(current.id);
    }, { rootMargin: "-24% 0px -58% 0px", threshold: 0 });

    sections.forEach(function (section) { observer.observe(section); });

    $$("[data-nav]").forEach(function (link) {
      link.addEventListener("click", function () {
        setActiveNav(link.getAttribute("data-nav"));
        closeNav();
      });
    });
  }

  function updateNavToggleLabel() {
    const toggle = $("[data-nav-toggle]");
    if (!toggle) return;
    toggle.setAttribute("aria-label", t(state.navOpen ? "a11y.menuClose" : "a11y.menu"));
    toggle.setAttribute("title", t(state.navOpen ? "a11y.menuClose" : "a11y.menu"));
  }

  function openNav() {
    const mast = $(".mast");
    const toggle = $("[data-nav-toggle]");
    const scrim = $("[data-nav-scrim]");
    if (!mast || !toggle) return;
    state.navOpen = true;
    mast.classList.add("is-open");
    toggle.classList.add("is-open");
    toggle.setAttribute("aria-expanded", "true");
    if (scrim) scrim.hidden = false;
    updateNavToggleLabel();
  }

  function closeNav() {
    const mast = $(".mast");
    const toggle = $("[data-nav-toggle]");
    const scrim = $("[data-nav-scrim]");
    if (!mast || !toggle) return;
    state.navOpen = false;
    mast.classList.remove("is-open");
    toggle.classList.remove("is-open");
    toggle.setAttribute("aria-expanded", "false");
    if (scrim) scrim.hidden = true;
    updateNavToggleLabel();
  }

  function toggleNav() {
    if (state.navOpen) closeNav();
    else openNav();
  }

  function initNavigation() {
    initScrollSpy();
    const verify = $("#verify");
    if (location.hash === "#verify") verify.open = true;
    $(".download-trust").addEventListener("click", () => { verify.open = true; });
    const toggle = $("[data-nav-toggle]");
    if (toggle) toggle.addEventListener("click", function (event) {
      event.stopPropagation();
      toggleNav();
    });
    const scrim = $("[data-nav-scrim]");
    if (scrim) scrim.addEventListener("click", closeNav);
    document.addEventListener("click", function (event) {
      if (state.navOpen && !event.target.closest(".mast")) closeNav();
    });
    window.addEventListener("resize", function () {
      if (window.innerWidth > 1050) closeNav();
    });
  }

  /* ---------------------------------------------------------------------- */
  /* Stage tabs + Studio callouts                                           */
  /* ---------------------------------------------------------------------- */

  function setStageView(view, moveFocus) {
    if (!["playground", "studio", "capture"].includes(view)) return;
    state.view = view;

    $$("[data-stage-tab]").forEach(function (button) {
      const active = button.getAttribute("data-stage-tab") === view;
      button.classList.toggle("is-active", active);
      button.setAttribute("aria-selected", active ? "true" : "false");
      button.tabIndex = active ? 0 : -1;
      if (active && moveFocus) button.focus();
    });

    $$("[data-stage-view]").forEach(function (panel) {
      const active = panel.getAttribute("data-stage-view") === view;
      panel.classList.toggle("is-active", active);
      panel.hidden = !active;
    });

    if (view === "studio") renderStudioCaption();
    if (view === "capture") {
      const image = $("[data-capture-image]");
      if (image) image.setAttribute("loading", "eager");
    }
  }

  function renderStudioImage() {
    const studio = $("[data-studio-image]");
    if (studio) {
      const base = "./assets/arem-studio-" + state.lang;
      if (studio.getAttribute("src") !== base + ".png") {
        studio.previousElementSibling.srcset = base + "-720.webp 720w, " + base + ".webp 2082w";
        studio.src = base + ".png";
      }
      studio.setAttribute("alt", t("studio.image.alt"));
    }
    const capture = $("[data-capture-image]");
    if (capture) capture.setAttribute("alt", t("capture.image.alt"));
  }

  function setStudioCallout(index) {
    const safeIndex = Math.max(0, Math.min(STUDIO_CALLOUTS.length - 1, Number(index) || 0));
    state.callout = safeIndex;
    const config = STUDIO_CALLOUTS[safeIndex];

    $$("[data-callout]").forEach(function (button) {
      button.classList.toggle("is-active", Number(button.getAttribute("data-callout")) === safeIndex);
    });

    const focus = $("[data-studio-focus]");
    if (focus) {
      focus.style.left = config.left;
      focus.style.top = config.top;
      focus.style.width = config.width;
      focus.style.height = config.height;
    }

    const number = $("[data-studio-callout-number]");
    if (number) number.textContent = config.number;

    const caption = $("[data-studio-caption]");
    if (caption) caption.textContent = t(config.body);
  }

  function renderStudioCaption() {
    setStudioCallout(state.callout);
  }

  function initStageTabs() {
    $$("[data-stage-tab]").forEach(function (button) {
      button.addEventListener("click", function () {
        setStageView(button.getAttribute("data-stage-tab"));
      });
    });

    const tablist = $(".stage-chapters");
    if (tablist) {
      tablist.addEventListener("keydown", function (event) {
        if (!["ArrowRight", "ArrowLeft", "Home", "End"].includes(event.key)) return;
        const tabs = $$("[data-stage-tab]", tablist);
        const current = tabs.findIndex(function (tab) { return tab.classList.contains("is-active"); });
        let next = current;
        if (event.key === "ArrowRight") next = (current + 1) % tabs.length;
        if (event.key === "ArrowLeft") next = (current - 1 + tabs.length) % tabs.length;
        if (event.key === "Home") next = 0;
        if (event.key === "End") next = tabs.length - 1;
        event.preventDefault();
        setStageView(tabs[next].getAttribute("data-stage-tab"), true);
      });
    }

    $$("[data-callout]").forEach(function (button) {
      button.addEventListener("click", function () {
        setStudioCallout(button.getAttribute("data-callout"));
      });
    });
  }

  /* ---------------------------------------------------------------------- */
  /* Interactive context menu                                               */
  /* ---------------------------------------------------------------------- */

  function nativeItem(key, itemIcon, children) {
    return { key: key, icon: itemIcon, kind: "native", children: children };
  }

  function customItem(key, itemIcon, children) {
    return { key: key, icon: itemIcon, kind: "custom", children: children };
  }

  const SEPARATOR = { separator: true };

  function copyPathChildren() {
    return [
      nativeItem("menu.fullPath", "file"),
      nativeItem("menu.posixPath", "code"),
      nativeItem("menu.fileName", "terminal"),
      nativeItem("menu.quotedPath", "copy"),
      nativeItem("menu.containingFolder", "folder")
    ];
  }

  function developChildren() {
    return [
      customItem("menu.openCode", "code"),
      customItem("menu.gitBash", "git"),
      customItem("menu.gitGui", "git")
    ];
  }

  function gotoChildren() {
    return [
      nativeItem("menu.parentFolder", "folder"),
      nativeItem("menu.src", "folder"),
      nativeItem("menu.docs", "folder")
    ];
  }

  function openWithChildren() {
    return [
      customItem("menu.vscode", "code"),
      customItem("menu.notepad", "file"),
      customItem("menu.chooseApp", "plus")
    ];
  }

  function moreExplorerChildren() {
    return [
      customItem("menu.sevenZip", "archive"),
      customItem("menu.giveAccess", "share"),
      customItem("menu.previousVersions", "refresh")
    ];
  }

  function systemChildren() {
    return [
      customItem("menu.settings", "settings"),
      customItem("menu.displaySettings", "monitor"),
      customItem("menu.taskManager", "monitor")
    ];
  }

  function viewChildren() {
    return [
      nativeItem("menu.largeIcons", "eye"),
      nativeItem("menu.details", "sort"),
      nativeItem("menu.showHidden", "eye")
    ];
  }

  function sortChildren() {
    return [
      nativeItem("menu.sortName", "sort"),
      nativeItem("menu.sortDate", "sort"),
      nativeItem("menu.sortType", "sort"),
      nativeItem("menu.sortSize", "sort")
    ];
  }

  function newChildren() {
    return [
      nativeItem("menu.newFolder", "folder"),
      nativeItem("menu.newText", "file")
    ];
  }

  function taskbarWindowsChildren() {
    return [
      customItem("menu.taskManager", "monitor"),
      customItem("menu.terminal", "terminal"),
      customItem("menu.settings", "settings")
    ];
  }

  function buildBaseMenu(target) {
    if (target === "main" || target === "notes") {
      const items = [
        nativeItem("menu.open", "folder"),
        customItem("menu.openTerminal", "terminal"),
        customItem("menu.openCode", "code"),
        SEPARATOR
      ];
      if (target === "notes") items.splice(2, 0, nativeItem("menu.openNotepad", "file"));
      items.push(
        customItem("menu.copyPath", "copy", copyPathChildren())
      );
      if (target === "main") {
        items.push(
          customItem("menu.develop", "code", developChildren()),
          customItem("menu.goto", "route", gotoChildren())
        );
      }
      items.push(
        SEPARATOR,
        nativeItem("menu.openWith", "folder", openWithChildren()),
        nativeItem("menu.share", "share"),
        nativeItem("menu.favorites", "star"),
        nativeItem("menu.compress", "archive"),
        nativeItem("menu.moreCommands", "more", moreExplorerChildren()),
        nativeItem("menu.system", "settings", systemChildren())
      );
      return items;
    }

    if (target === "projects") {
      return [
        nativeItem("menu.open", "folder"),
        customItem("menu.openNewWindow", "monitor"),
        customItem("menu.openTerminal", "terminal"),
        customItem("menu.openCode", "code"),
        SEPARATOR,
        customItem("menu.copyPath", "copy", copyPathChildren()),
        customItem("menu.develop", "code", developChildren()),
        customItem("menu.goto", "route", gotoChildren()),
        SEPARATOR,
        nativeItem("menu.giveAccess", "share"),
        nativeItem("menu.compress", "archive"),
        nativeItem("menu.previousVersions", "refresh"),
        nativeItem("menu.moreCommands", "more", moreExplorerChildren()),
        nativeItem("menu.system", "settings", systemChildren())
      ];
    }

    if (target === "blank") {
      return [
        nativeItem("menu.view", "eye", viewChildren()),
        nativeItem("menu.sort", "sort", sortChildren()),
        nativeItem("menu.refresh", "refresh"),
        SEPARATOR,
        nativeItem("menu.paste", "paste"),
        nativeItem("menu.new", "plus", newChildren()),
        SEPARATOR,
        customItem("menu.openTerminal", "terminal"),
        nativeItem("menu.displaySettings", "monitor"),
        nativeItem("menu.personalize", "sparkle")
      ];
    }

    return [
      customItem("menu.windows", "windows", taskbarWindowsChildren()),
      SEPARATOR,
      nativeItem("menu.taskManager", "monitor"),
      nativeItem("menu.terminal", "terminal"),
      nativeItem("menu.settings", "settings"),
      SEPARATOR,
      nativeItem("menu.taskbarSettings", "settings"),
      nativeItem("menu.lock", "lock"),
      nativeItem("menu.signOut", "arrow-right")
    ];
  }

  function compactSeparators(items) {
    const result = [];
    items.forEach(function (item) {
      if (item && item.separator) {
        if (result.length && !result[result.length - 1].separator) result.push(item);
      } else if (item) {
        result.push(item);
      }
    });
    while (result.length && result[result.length - 1].separator) result.pop();
    return result;
  }

  function menuForState() {
    let items = compactSeparators(buildBaseMenu(state.demo.target));
    const scene = state.demo.scene;

    if (scene === "off") {
      items = compactSeparators(items.filter(function (item) {
        return item.separator || item.kind === "native";
      }).map(function (item) {
        if (item.separator) return item;
        return {
          key: item.key,
          icon: item.icon,
          kind: "native",
          children: item.children ? item.children.filter(function (child) { return child.kind === "native"; }) : undefined
        };
      }));
    } else if (scene === "dev") {
      if (["main", "notes", "projects"].includes(state.demo.target)) {
        items = items.slice();
        let insertAt = items.findIndex(function (item) { return item.key === "menu.openCode"; });
        insertAt = insertAt >= 0 ? insertAt + 1 : Math.min(3, items.length);
        items.splice(insertAt, 0, customItem("menu.gitBash", "git"), customItem("menu.gitGui", "git"));
      }
      if (state.demo.target === "taskbar") {
        items = items.slice();
        const settingsIndex = items.findIndex(function (item) { return item.key === "menu.taskbarSettings"; });
        if (settingsIndex >= 0) items.splice(settingsIndex, 0, customItem("menu.terminal", "terminal"));
      }
      items = compactSeparators(items);
    } else if (scene === "daily") {
      const removed = ["menu.openCode", "menu.develop", "menu.goto", "menu.gitBash", "menu.gitGui", "menu.personalize"];
      items = compactSeparators(items.filter(function (item) { return item.separator || !removed.includes(item.key); }));
    } else if (scene === "minimal") {
      const minimalKeys = {
        main: ["menu.open", "menu.openTerminal", "menu.copyPath", "menu.openWith", "menu.moreCommands"],
        notes: ["menu.open", "menu.openNotepad", "menu.copyPath", "menu.openWith"],
        projects: ["menu.open", "menu.openTerminal", "menu.copyPath", "menu.moreCommands"],
        blank: ["menu.view", "menu.refresh", "menu.new", "menu.openTerminal"],
        taskbar: ["menu.windows", "menu.taskManager", "menu.settings", "menu.lock"]
      }[state.demo.target] || ["menu.open"];
      items = compactSeparators(items.filter(function (item) {
        return item.separator || minimalKeys.includes(item.key);
      }));
    }

    return compactSeparators(items);
  }

  function labelOf(item) {
    return t(item.key);
  }

  function searchMenu(items, query) {
    const normalized = query.toLocaleLowerCase(state.lang === "zh" ? "zh-CN" : "en-US");
    const results = [];
    const seen = new Set();

    items.forEach(function (item) {
      if (item.separator) return;
      const ownLabel = labelOf(item).toLocaleLowerCase(state.lang === "zh" ? "zh-CN" : "en-US");
      if (ownLabel.includes(normalized)) {
        if (!seen.has(item.key)) {
          seen.add(item.key);
          results.push(item);
        }
      }
      if (item.children) {
        item.children.forEach(function (child) {
          const childLabel = labelOf(child).toLocaleLowerCase(state.lang === "zh" ? "zh-CN" : "en-US");
          if (childLabel.includes(normalized) && !seen.has(item.key + "|" + child.key)) {
            seen.add(item.key + "|" + child.key);
            results.push({
              key: child.key,
              icon: child.icon,
              kind: child.kind,
              parentKey: item.key
            });
          }
        });
      }
    });

    return results;
  }

  function classicMenuForState() {
    const map = {
      main: [
        nativeItem("menu.open", "folder"),
        nativeItem("menu.openWith", "folder"),
        nativeItem("menu.share", "share"),
        SEPARATOR,
        nativeItem("menu.compress", "archive"),
        nativeItem("menu.system", "settings")
      ],
      notes: [
        nativeItem("menu.open", "file"),
        nativeItem("menu.openNotepad", "file"),
        nativeItem("menu.openWith", "folder"),
        SEPARATOR,
        nativeItem("menu.share", "share"),
        nativeItem("menu.compress", "archive")
      ],
      projects: [
        nativeItem("menu.open", "folder"),
        nativeItem("menu.openNewWindow", "monitor"),
        nativeItem("menu.share", "share"),
        SEPARATOR,
        nativeItem("menu.compress", "archive"),
        nativeItem("menu.system", "settings")
      ],
      blank: [
        nativeItem("menu.view", "eye"),
        nativeItem("menu.sort", "sort"),
        nativeItem("menu.refresh", "refresh"),
        SEPARATOR,
        nativeItem("menu.new", "plus"),
        nativeItem("menu.displaySettings", "monitor")
      ],
      taskbar: [
        nativeItem("menu.taskManager", "monitor"),
        nativeItem("menu.taskbarSettings", "settings"),
        SEPARATOR,
        nativeItem("menu.settings", "settings"),
        nativeItem("menu.lock", "lock"),
        nativeItem("menu.signOut", "arrow-right")
      ]
    };
    return map[state.demo.target] || map.main;
  }

  function renderMenuRow(item, index, searchMode) {
    if (item.separator) return '<div class="menu-separator" role="separator"></div>';
    const hasChildren = Array.isArray(item.children) && item.children.length > 0;
    const parentPrefix = item.parentKey && searchMode
      ? '<span class="menu-path">' + escapeHtml(t(item.parentKey)) + " / </span>"
      : "";
    const tag = item.kind
      ? '<span class="menu-tag' + (item.kind === "custom" ? " menu-tag--custom" : "") + '">' +
        escapeHtml(t(item.kind === "custom" ? "menu.tag.custom" : "menu.tag.native")) + "</span>"
      : "";
    const chevron = hasChildren ? '<span class="menu-chevron">' + icon("chevron-right") + "</span>" : "";

    return '<button type="button" class="menu-item' + (hasChildren ? " has-submenu" : "") + '"' +
      ' role="menuitem" data-menu-index="' + index + '"' +
      ' aria-haspopup="' + (hasChildren ? "menu" : "false") + '"' +
      (hasChildren ? ' aria-expanded="false"' : "") + ">" +
      '<span class="menu-leading">' + icon(item.icon || "file") + "</span>" +
      '<span class="menu-label">' + parentPrefix + escapeHtml(labelOf(item)) + "</span>" +
      tag + chevron +
      "</button>";
  }

  function renderMenuRows() {
    const layer = $("[data-menu-layer]");
    if (!layer || !state.demo.open) return;
    const list = $("[data-menu-list]", layer);
    if (!list) return;

    const baseItems = menuForState();
    const query = state.demo.query.trim();
    const searchMode = query.length > 0;
    const rows = searchMode ? searchMenu(baseItems, query) : baseItems;
    state.demo.menuRows = rows;

    list.innerHTML = rows.length
      ? rows.map(function (item, index) { return renderMenuRow(item, index, searchMode); }).join("")
      : '<p class="menu-empty">' + escapeHtml(t("demo.menu.noResults")) + "</p>";

    const count = rows.filter(function (item) { return !item.separator; }).length;
    const countLabel = $("[data-menu-count]", layer);
    if (countLabel) countLabel.textContent = t("demo.menu.itemCount", { count: count });
    const hint = $("[data-menu-hint]", layer);
    if (hint) hint.textContent = t("demo.menu.hint");

    const clear = $("[data-clear-search]", layer);
    if (clear) clear.hidden = !state.demo.query;

    closeSubmenu();
  }

  function renderClassicMenu() {
    state.demo.classicRows = classicMenuForState();
    const rows = state.demo.classicRows.map(function (item, index) {
      if (item.separator) return '<div class="classic-sep" role="separator"></div>';
      return '<button type="button" class="classic-item" role="menuitem" data-classic-index="' + index + '">' +
        '<span class="menu-leading">' + icon(item.icon || "file") + "</span>" +
        '<span class="menu-label">' + escapeHtml(labelOf(item)) + "</span>" +
        "</button>";
    }).join("");

    return '<div class="arem-menu is-classic" role="menu" aria-label="' + escapeHtml(t("demo.menu.classicTitle")) + '">' +
      '<div class="classic-title"><strong>' + escapeHtml(t("demo.menu.classicTitle")) + "</strong><span>" +
      escapeHtml(t("demo.menu.classicNote")) + "</span></div>" +
      '<div class="classic-list">' + rows + "</div>" +
      '<div class="classic-foot">' + escapeHtml(TARGETS[state.demo.target].path) + "</div>" +
      "</div>";
  }

  function renderDemoMenu() {
    const layer = $("[data-menu-layer]");
    if (!layer) return;

    if (!state.demo.open) {
      layer.hidden = true;
      layer.innerHTML = "";
      state.demo.menuRows = [];
      state.demo.openSubmenu = null;
      updateRendererPill();
      return;
    }

    layer.hidden = false;
    const target = TARGETS[state.demo.target] || TARGETS.main;
    const anchor = state.demo.target === "taskbar" ? "taskbar" : "default";
    let markup = "";

    if (state.demo.bypass) {
      markup = '<div class="menu-wrap" data-anchor="' + anchor + '">' + renderClassicMenu() + "</div>";
      layer.innerHTML = markup;
      updateRendererPill();
      return;
    }

    const quickBar = QUICK_ACTIONS.map(function (action) {
      const label = t("demo.quick." + action.action);
      return '<button type="button" class="quick-action" data-quick="' + action.action + '" aria-label="' +
        escapeHtml(label) + '">' + icon(action.icon) + '<span class="quick-tip">' + escapeHtml(label) + "</span></button>";
    }).join("");

    markup = '<div class="menu-wrap" data-anchor="' + anchor + '">' +
      '<div class="arem-menu" role="menu" aria-label="' + escapeHtml(t("demo.menu.aria")) + '">' +
      '<div class="menu-head">' +
      '<div class="menu-context">' + icon(target.icon) + "<span>" + escapeHtml(target.path) + "</span></div>" +
      '<span class="menu-brand">Arem ' + escapeHtml(VERSION) + '</span>' +
      "</div>" +
      '<div class="quick-bar" role="group" aria-label="' + escapeHtml(t("demo.quick.aria")) + '">' + quickBar + "</div>" +
      '<div class="menu-search-row">' + icon("search") +
      '<input class="menu-search" type="text" role="searchbox" autocomplete="off" spellcheck="false" ' +
      'aria-label="' + escapeHtml(t("demo.menu.search")) + '" placeholder="' + escapeHtml(t("demo.menu.search")) + '">' +
      '<button type="button" class="menu-search-clear" data-clear-search aria-label="' + escapeHtml(t("demo.menu.clearSearch")) + '"' +
      (state.demo.query ? "" : " hidden") + ">" + icon("close") + "</button>" +
      "</div>" +
      '<div class="menu-list" data-menu-list role="presentation"></div>' +
      '<div class="menu-foot"><span data-menu-count></span><span class="menu-foot-hint" data-menu-hint></span></div>' +
      "</div>" +
      '<div class="demo-submenu" data-submenu role="menu" hidden></div>' +
      "</div>";

    layer.innerHTML = markup;
    const search = $(".menu-search", layer);
    if (search) search.value = state.demo.query;
    renderMenuRows();
    updateRendererPill();

    if (state.demo.pendingSearchFocus) {
      state.demo.pendingSearchFocus = false;
      window.setTimeout(function () {
        const current = $(".menu-search", layer);
        if (current) current.focus({ preventScroll: true });
      }, 120);
    }
  }

  function openSubmenu(index) {
    const layer = $("[data-menu-layer]");
    if (!layer) return;
    const item = state.demo.menuRows[index];
    if (!item || !item.children || !item.children.length) {
      closeSubmenu();
      return;
    }
    const submenu = $("[data-submenu]", layer);
    if (!submenu) return;

    if (state.demo.openSubmenu && state.demo.openSubmenu.index === index) return;

    state.demo.openSubmenu = { index: index, items: item.children.slice(), parentKey: item.key };
    $$(".menu-item", layer).forEach(function (row) {
      const isCurrent = Number(row.getAttribute("data-menu-index")) === index;
      row.classList.toggle("is-submenu-open", isCurrent);
      if (row.hasAttribute("aria-expanded")) row.setAttribute("aria-expanded", isCurrent ? "true" : "false");
    });

    submenu.innerHTML = '<div class="submenu-head">' + icon("chevron-right") + "<strong>" +
      escapeHtml(t("demo.menu.submenu", { parent: labelOf(item) })) + "</strong>" +
      '<button type="button" class="submenu-close" data-close-submenu aria-label="' +
      escapeHtml(t("demo.menu.closeSubmenu")) + '">' + icon("close") + "</button></div>" +
      '<div class="submenu-list">' + item.children.map(function (child, childIndex) {
        return '<button type="button" class="submenu-item" role="menuitem" data-submenu-index="' + childIndex + '">' +
          '<span class="menu-leading">' + icon(child.icon || "file") + "</span>" +
          '<span class="menu-label">' + escapeHtml(labelOf(child)) + "</span>" +
          "</button>";
      }).join("") + "</div>";
    submenu.hidden = false;

    const row = layer.querySelector('.menu-item[data-menu-index="' + index + '"]');
    if (row) {
      const rowRect = row.getBoundingClientRect();
      const menuRect = $(".arem-menu", layer).getBoundingClientRect();
      submenu.style.top = Math.max(0, rowRect.top - menuRect.top - 5) + "px";
      window.requestAnimationFrame(function () {
        const submenuRect = submenu.getBoundingClientRect();
        const stageRect = $(".stage").getBoundingClientRect();
        if (submenuRect.bottom > stageRect.bottom - 10) {
          const menuTop = $(".arem-menu", layer).getBoundingClientRect().top;
          const desired = Math.max(0, stageRect.bottom - 10 - submenuRect.height - menuTop);
          submenu.style.top = desired + "px";
        }
      });
    }
  }

  function closeSubmenu() {
    const layer = $("[data-menu-layer]");
    if (!layer) return;
    const submenu = $("[data-submenu]", layer);
    if (submenu) {
      submenu.hidden = true;
      submenu.innerHTML = "";
    }
    $$(".menu-item.is-submenu-open", layer).forEach(function (row) {
      row.classList.remove("is-submenu-open");
      if (row.hasAttribute("aria-expanded")) row.setAttribute("aria-expanded", "false");
    });
    state.demo.openSubmenu = null;
  }

  function updateRendererPill() {
    const pill = $("[data-renderer]");
    if (!pill) return;
    const mode = state.demo.bypass ? "bypass" : (TARGETS[state.demo.target] || TARGETS.main).renderer;
    const names = {
      runtime: "demo.renderer.runtime",
      compat: "demo.renderer.compat",
      bypass: "demo.renderer.bypass"
    };
    const details = {
      runtime: "demo.renderer.runtimeDetail",
      compat: "demo.renderer.compatDetail",
      bypass: "demo.renderer.bypassDetail"
    };
    pill.setAttribute("data-mode", mode);
    const name = $("[data-renderer-name]", pill);
    const detail = $("[data-renderer-detail]", pill);
    if (name) name.textContent = t(names[mode]);
    if (detail) detail.textContent = t(details[mode]);
  }

  function updateTargetVisuals() {
    $$("[data-target-pill]").forEach(function (pill) {
      const active = pill.getAttribute("data-target-pill") === state.demo.target;
      pill.classList.toggle("is-active", active);
      pill.setAttribute("aria-pressed", active ? "true" : "false");
    });
    $$(".file-row").forEach(function (row) {
      const active = row.getAttribute("data-target") === state.demo.target;
      row.classList.toggle("is-selected", active);
    });
    const blank = $(".explorer-blank");
    if (blank) blank.classList.toggle("is-target", state.demo.target === "blank");
    const taskbar = $(".taskbar");
    if (taskbar) taskbar.classList.toggle("is-target", state.demo.target === "taskbar");
    updateDemoAriaLabels();
  }

  function updateDemoAriaLabels() {
    const fileLabels = {
      main: "main.rs, " + t("demo.file.main.type"),
      notes: "notes.txt, " + t("demo.file.notes.type"),
      projects: "Projects/, " + t("demo.file.projects.type")
    };
    $$(".file-row").forEach(function (row) {
      const target = row.getAttribute("data-target");
      if (fileLabels[target]) row.setAttribute("aria-label", fileLabels[target] + ". " + t("a11y.demoFile") + ".");
    });
    const blank = $(".explorer-blank");
    if (blank) blank.setAttribute("aria-label", t("a11y.demoBlank"));
    const taskbar = $(".taskbar");
    if (taskbar) taskbar.setAttribute("aria-label", t("a11y.demoTaskbar"));
  }

  function updateSceneVisuals() {
    $$("[data-scene]").forEach(function (button) {
      const active = button.getAttribute("data-scene") === state.demo.scene;
      button.classList.toggle("is-active", active);
      button.setAttribute("aria-pressed", active ? "true" : "false");
    });
  }

  function updateBypassVisuals() {
    const toggle = $("[data-bypass-toggle]");
    if (!toggle) return;
    toggle.setAttribute("aria-pressed", state.demo.bypass ? "true" : "false");
  }

  function selectTarget(targetName, showJumpToast) {
    const target = TARGET_ALIASES[targetName] || targetName;
    if (!TARGETS[target]) return;
    state.demo.target = target;
    state.demo.query = "";
    state.demo.open = true;
    closeSubmenu();
    updateTargetVisuals();
    updateBypassVisuals();
    renderDemoMenu();
    if (showJumpToast) {
      const label = t(TARGETS[target].nameKey);
      showToast(t("toast.demoJump", { target: label }));
    }
  }

  function openMenuForTarget(targetName) {
    state.demo.open = true;
    state.demo.query = "";
    renderDemoMenu();
  }

  function closeDemoMenu() {
    if (!state.demo.open) return;
    state.demo.open = false;
    closeSubmenu();
    renderDemoMenu();
  }

  function executeMenuAction(item, parentKey) {
    const target = TARGETS[state.demo.target] || TARGETS.main;
    const targetLabel = t(target.nameKey);
    let message;
    if (parentKey) message = t("toast.child", { parent: t(parentKey), item: labelOf(item), target: targetLabel });
    else message = t("toast.item", { item: labelOf(item), target: targetLabel });
    showToast(message);
  }

  function showToast(message) {
    const toast = $("[data-toast]");
    if (!toast) return;
    window.clearTimeout(state.demo.toastTimer);
    toast.textContent = message;
    toast.hidden = false;
    // Restart the crisp entry animation even when a toast is already visible.
    toast.style.animation = "none";
    void toast.offsetWidth;
    toast.style.animation = "";
    state.demo.toastTimer = window.setTimeout(function () {
      toast.hidden = true;
    }, 3400);
  }

  function hideToast() {
    const toast = $("[data-toast]");
    if (!toast) return;
    window.clearTimeout(state.demo.toastTimer);
    toast.hidden = true;
  }

  function setScene(scene, announce) {
    if (!["off", "auto", "dev", "daily", "minimal"].includes(scene)) return;
    state.demo.scene = scene;
    state.demo.query = "";
    state.demo.open = true;
    updateSceneVisuals();
    renderDemoMenu();
    if (announce) {
      showToast(t("toast.scene", { scene: t("scene." + scene) }));
    }
  }

  function toggleBypass() {
    state.demo.bypass = !state.demo.bypass;
    state.demo.query = "";
    state.demo.open = true;
    updateBypassVisuals();
    renderDemoMenu();
    showToast(t(state.demo.bypass ? "toast.bypassOn" : "toast.bypassOff"));
  }

  function clearMenuSearch() {
    state.demo.query = "";
    const input = $(".menu-search");
    if (input) {
      input.value = "";
      input.focus({ preventScroll: true });
    }
    renderMenuRows();
  }

  function handleMenuRowActivation(index) {
    const item = state.demo.menuRows[index];
    if (!item) return;
    if (item.children && item.children.length) openSubmenu(index);
    else executeMenuAction(item, item.parentKey);
  }

  function handleStageClick(event) {
    const target = event.target;
    const chapter = target.closest("[data-stage-tab]");
    if (chapter) return;

    const sceneButton = target.closest("[data-scene]");
    if (sceneButton) {
      setScene(sceneButton.getAttribute("data-scene"), true);
      return;
    }

    const bypassButton = target.closest("[data-bypass-toggle]");
    if (bypassButton) {
      toggleBypass();
      return;
    }

    const quickButton = target.closest("[data-quick]");
    if (quickButton) {
      const action = quickButton.getAttribute("data-quick");
      const actionLabel = t("demo.quick." + action);
      showToast(t("toast.quick", { action: state.lang === "en" ? actionLabel.toLowerCase() : actionLabel }));
      return;
    }

    const menuRow = target.closest(".menu-item");
    if (menuRow) {
      handleMenuRowActivation(Number(menuRow.getAttribute("data-menu-index")));
      return;
    }

    const submenuRow = target.closest(".submenu-item");
    if (submenuRow && state.demo.openSubmenu) {
      const item = state.demo.openSubmenu.items[Number(submenuRow.getAttribute("data-submenu-index"))];
      if (item) executeMenuAction(item, state.demo.openSubmenu.parentKey);
      return;
    }

    const closeSubmenuButton = target.closest("[data-close-submenu]");
    if (closeSubmenuButton) {
      closeSubmenu();
      return;
    }

    const classicRow = target.closest(".classic-item");
    if (classicRow) {
      const item = state.demo.classicRows[Number(classicRow.getAttribute("data-classic-index"))];
      if (item) executeMenuAction(item);
      return;
    }

    const clearSearch = target.closest("[data-clear-search]");
    if (clearSearch) {
      clearMenuSearch();
      return;
    }

    const callout = target.closest("[data-callout]");
    if (callout) {
      setStudioCallout(callout.getAttribute("data-callout"));
      return;
    }

    const pill = target.closest("[data-target-pill]");
    if (pill) {
      selectTarget(pill.getAttribute("data-target-pill"));
      return;
    }

    const targetElement = target.closest("[data-target]");
    if (targetElement) {
      selectTarget(targetElement.getAttribute("data-target"));
      return;
    }

    if (state.demo.open && !target.closest(".menu-wrap")) closeDemoMenu();
  }

  function handleStageContextMenu(event) {
    const targetElement = event.target.closest("[data-target]");
    if (!targetElement) return;
    event.preventDefault();
    selectTarget(targetElement.getAttribute("data-target"));
  }

  function handleSearchInput(event) {
    if (!event.target.classList || !event.target.classList.contains("menu-search")) return;
    state.demo.query = event.target.value;
    if (state.demo.openSubmenu) closeSubmenu();
    renderMenuRows();
  }

  function handleStagePointerOver(event) {
    if (!state.demo.open || state.demo.bypass) return;
    const row = event.target.closest(".menu-item.has-submenu");
    if (row) {
      const index = Number(row.getAttribute("data-menu-index"));
      if (!state.demo.openSubmenu || state.demo.openSubmenu.index !== index) openSubmenu(index);
      return;
    }
    if (event.target.closest(".menu-list")) closeSubmenu();
  }

  function handleStageFocusIn(event) {
    if (!state.demo.open || state.demo.bypass) return;
    const row = event.target.closest(".menu-item.has-submenu");
    if (row) openSubmenu(Number(row.getAttribute("data-menu-index")));
  }

  function handleGlobalKeydown(event) {
    if (event.key === "Escape") {
      if (state.navOpen) {
        closeNav();
        return;
      }
      if (state.demo.open) {
        if (state.demo.openSubmenu) closeSubmenu();
        else closeDemoMenu();
      }
      return;
    }

    if (!state.demo.open || state.demo.bypass) return;
    if (!["ArrowDown", "ArrowUp", "ArrowRight", "ArrowLeft", "Home", "End"].includes(event.key)) return;

    const active = document.activeElement;
    const submenuList = active && active.closest ? active.closest(".submenu-list") : null;
    const menuList = active && active.closest ? active.closest(".menu-list") : null;
    const search = active && active.classList && active.classList.contains("menu-search");
    if (!submenuList && !menuList && !search) return;

    if (event.key === "Escape") return;

    if (event.key === "ArrowRight" && menuList) {
      const row = active.closest(".menu-item.has-submenu");
      if (row) {
        event.preventDefault();
        openSubmenu(Number(row.getAttribute("data-menu-index")));
        const first = $(".submenu-item");
        if (first) first.focus();
      }
      return;
    }

    if (event.key === "ArrowLeft" && submenuList) {
      event.preventDefault();
      const openIndex = state.demo.openSubmenu ? state.demo.openSubmenu.index : -1;
      closeSubmenu();
      if (openIndex >= 0) {
        const parent = $(('.menu-item[data-menu-index="' + openIndex + '"]'));
        if (parent) parent.focus();
      }
      return;
    }

    const container = submenuList || menuList || (state.demo.open ? $("[data-menu-list]") : null);
    if (!container) return;
    const items = $$(submenuList ? ".submenu-item" : ".menu-item", container);
    if (!items.length) return;
    const currentIndex = items.indexOf(active);
    let next = currentIndex;
    if (event.key === "ArrowDown") next = currentIndex < 0 ? 0 : (currentIndex + 1) % items.length;
    if (event.key === "ArrowUp") next = currentIndex <= 0 ? items.length - 1 : currentIndex - 1;
    if (event.key === "Home") next = 0;
    if (event.key === "End") next = items.length - 1;
    if (["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) {
      event.preventDefault();
      items[next].focus();
    }
  }

  function initDemo() {
    const stage = $("[data-stage]");
    if (!stage) return;
    stage.addEventListener("click", handleStageClick);
    stage.addEventListener("contextmenu", handleStageContextMenu);
    stage.addEventListener("input", handleSearchInput);
    stage.addEventListener("pointerover", handleStagePointerOver);
    stage.addEventListener("focusin", handleStageFocusIn);
    document.addEventListener("keydown", handleGlobalKeydown);
    stage.addEventListener("keydown", function (event) {
      if (event.key !== "Enter" && event.key !== " ") return;
      const target = event.target.closest("[data-target]");
      if (!target || target.tagName === "BUTTON") return;
      event.preventDefault();
      selectTarget(target.getAttribute("data-target"));
    });

    updateTargetVisuals();
    updateSceneVisuals();
    updateBypassVisuals();
    updateRendererPill();

    // Bind controls immediately. Build the initial menu once near the viewport.
    if (!("IntersectionObserver" in window)) {
      renderDemoMenu();
      return;
    }
    const observer = new IntersectionObserver(([entry]) => {
      if (!entry.isIntersecting) return;
      observer.disconnect();
      if (state.demo.open && !$("[data-menu-layer]", stage).childElementCount) {
        renderDemoMenu();
      }
    }, { rootMargin: "240px" });
    observer.observe(stage);
  }

  /* ---------------------------------------------------------------------- */
  /* Benchmark replay                                                       */
  /* ---------------------------------------------------------------------- */

  function barElements() {
    return $$(".bar-row").map(function (row) {
      const fill = $(".bar-fill", row);
      if (!fill) return null;
      return {
        row: row,
        fill: fill,
        readout: $("[data-bar-ms]", row),
        milliseconds: Number(fill.getAttribute("data-ms"))
      };
    }).filter(Boolean);
  }

  function setBarsAt(elapsed, maxMs) {
    barElements().forEach(function (bar) {
      const value = Math.min(bar.milliseconds, elapsed);
      bar.fill.style.width = (value / maxMs * 100).toFixed(5) + "%";
      if (bar.readout) bar.readout.textContent = value.toFixed(2);
    });
  }

  function setFinalBars() {
    const bars = barElements();
    const maxMs = Math.max.apply(null, bars.map(function (bar) { return bar.milliseconds; }));
    bars.forEach(function (bar) {
      bar.fill.style.width = (bar.milliseconds / maxMs * 100).toFixed(5) + "%";
      if (bar.readout) bar.readout.textContent = bar.milliseconds.toFixed(2);
      bar.row.classList.remove("is-live");
    });
  }

  function updateReplayButton() {
    const button = $("[data-replay]");
    if (!button) return;
    const label = $("[data-replay-label]", button);
    if (label) label.textContent = t(state.replaying ? "speed.replaying" : "speed.replay");
    button.classList.toggle("is-replaying", state.replaying);
    button.disabled = state.replaying;
  }

  function replayBenchmark() {
    if (state.replaying) return;
    const bars = barElements();
    if (!bars.length) return;
    const maxMs = Math.max.apply(null, bars.map(function (bar) { return bar.milliseconds; }));

    if (reducedMotion.matches) {
      setFinalBars();
      return;
    }

    state.replaying = true;
    updateReplayButton();
    bars.forEach(function (bar) { bar.row.classList.add("is-live"); });
    setBarsAt(0, maxMs);

    let started = 0;
    function frame(timestamp) {
      if (!started) started = timestamp;
      const elapsed = timestamp - started;
      setBarsAt(elapsed, maxMs);

      if (elapsed < maxMs) {
        window.requestAnimationFrame(frame);
      } else {
        state.replaying = false;
        setFinalBars();
        updateReplayButton();
      }
    }
    window.requestAnimationFrame(frame);
  }

  function focusScenario(scenario) {
    if (scenario !== "full" && scenario !== "custom") return;
    state.scenario = scenario;
    $$("[data-scenario]").forEach(function (button) {
      const active = button.getAttribute("data-scenario") === scenario;
      button.classList.toggle("is-active", active);
      button.setAttribute("aria-pressed", active ? "true" : "false");
    });
    $$("[data-scenario-group]").forEach(function (group) {
      group.classList.toggle("is-focused", group.getAttribute("data-scenario-group") === scenario);
    });
  }

  function initBenchmark() {
    $$("[data-scenario]").forEach(function (button) {
      button.addEventListener("click", function () {
        focusScenario(button.getAttribute("data-scenario"));
      });
    });
    const replay = $("[data-replay]");
    if (replay) replay.addEventListener("click", replayBenchmark);
    focusScenario(state.scenario);
    setFinalBars();
    updateReplayButton();
  }

  /* ---------------------------------------------------------------------- */
  /* Bento: accent, density, inspector                                      */
  /* ---------------------------------------------------------------------- */

  function initBento() {
    $$("[data-accent]").forEach(function (button) {
      button.addEventListener("click", function () {
        selectAccent(button.getAttribute("data-accent"));
      });
    });

    $$("[data-density]").forEach(function (button) {
      button.addEventListener("click", function () {
        const density = button.getAttribute("data-density");
        const menu = $("[data-mini-menu]");
        if (menu) menu.setAttribute("data-density", density);
        $$("[data-density]").forEach(function (candidate) {
          const active = candidate === button;
          candidate.classList.toggle("is-active", active);
          candidate.setAttribute("aria-pressed", active ? "true" : "false");
        });
      });
    });

    $$("[data-inspector-index]").forEach(function (button) {
      button.addEventListener("click", function () {
        setInspector(Number(button.getAttribute("data-inspector-index")));
      });
    });

    syncAccentUI();
    setInspector(0);
  }

  function setInspector(index) {
    const safeIndex = Math.max(0, Math.min(INSPECTOR_ROWS.length - 1, Number(index) || 0));
    state.inspector = safeIndex;
    const row = INSPECTOR_ROWS[safeIndex];

    $$("[data-inspector-index]").forEach(function (button) {
      const active = Number(button.getAttribute("data-inspector-index")) === safeIndex;
      button.classList.toggle("is-active", active);
      button.setAttribute("aria-pressed", active ? "true" : "false");
    });

    const body = $("[data-inspector-body]");
    if (body) body.innerHTML = t(row.body);
    const rule = $(".detail-rule");
    if (rule) rule.textContent = row.rule;
  }

  function renderInspector() {
    setInspector(state.inspector);
  }

  /* ---------------------------------------------------------------------- */
  /* TOML viewer + copies                                                   */
  /* ---------------------------------------------------------------------- */

  function escapeText(value) {
    return escapeHtml(value);
  }

  function highlightTomlValue(value) {
    const tokenPattern = /("(?:[^"\\]|\\.)*"|\b(?:true|false)\b|\b\d+(?:\.\d+)?\b|[\[\]{}])/g;
    let html = "";
    let lastIndex = 0;
    value.replace(tokenPattern, function (token, match, offset) {
      html += escapeText(value.slice(lastIndex, offset));
      let tokenClass = "tok-bracket";
      if (token.startsWith('"')) tokenClass = "tok-str";
      else if (token === "true" || token === "false") tokenClass = "tok-bool";
      else if (/^\d/.test(token)) tokenClass = "tok-num";
      html += '<span class="' + tokenClass + '">' + escapeText(token) + "</span>";
      lastIndex = offset + token.length;
      return token;
    });
    html += escapeText(value.slice(lastIndex));
    return html;
  }

  function highlightToml(code) {
    return code.split("\n").map(function (line) {
      if (/^\s*#/.test(line)) return '<span class="tok-comment">' + escapeText(line) + "</span>";
      if (/^\s*\[\[.*\]\]\s*$/.test(line) || /^\s*\[[^\]]+\]\s*$/.test(line)) {
        return '<span class="tok-head">' + escapeText(line) + "</span>";
      }
      const keyMatch = line.match(/^(\s*)([A-Za-z0-9_.-]+)(\s*)=(\s*)(.*)$/);
      if (!keyMatch) return escapeText(line);
      return keyMatch[1] + '<span class="tok-key">' + escapeText(keyMatch[2]) + "</span>" +
        keyMatch[3] + '<span class="tok-bracket">=</span>' + keyMatch[4] +
        highlightTomlValue(keyMatch[5]);
    }).join("\n");
  }

  function currentTomlSnippet() {
    const snippets = DATA.snippets[state.lang] || DATA.snippets.en;
    return snippets[state.tomlTab] || snippets.hide;
  }

  function renderToml() {
    const snippets = DATA.snippets[state.lang] || DATA.snippets.en;
    const code = snippets[state.tomlTab] || snippets.hide;
    const target = $("[data-toml-code]");
    if (target) target.innerHTML = highlightToml(code);
    $$("[data-toml-tab]").forEach(function (button) {
      const active = button.getAttribute("data-toml-tab") === state.tomlTab;
      button.classList.toggle("is-active", active);
      button.setAttribute("aria-selected", active ? "true" : "false");
    });
  }

  function setTomlTab(tab) {
    if (!["hide", "filter", "taskbar", "fast", "shell"].includes(tab)) return;
    state.tomlTab = tab;
    renderToml();
  }

  function updateCopyLabels() {
    const tomlButton = $("[data-copy-toml]");
    if (tomlButton) {
      const label = $("[data-copy-label]", tomlButton);
      if (label) label.textContent = t(tomlButton.classList.contains("is-copied") ? "toml.copied" : "toml.copy");
    }
    const terminalButton = $("[data-copy-terminal]");
    if (terminalButton) {
      const label = $("[data-copy-label]", terminalButton);
      if (label) label.textContent = t(terminalButton.classList.contains("is-copied") ? "oss.terminal.copied" : "oss.terminal.copy");
    }
  }

  function copyText(text) {
    if (navigator.clipboard && window.isSecureContext) {
      try {
        return navigator.clipboard.writeText(text).catch(function () { return legacyCopy(text); });
      } catch (error) {
        return Promise.resolve(legacyCopy(text));
      }
    }
    return Promise.resolve(legacyCopy(text));
  }

  function legacyCopy(text) {
    const area = document.createElement("textarea");
    area.value = text;
    area.setAttribute("readonly", "");
    area.style.position = "fixed";
    area.style.top = "-1000px";
    area.style.left = "-1000px";
    document.body.appendChild(area);
    area.select();
    try { document.execCommand("copy"); } catch (error) { /* clipboard is a progressive enhancement */ }
    area.remove();
  }

  function markCopied(button, copyKey, copiedKey) {
    if (!button) return;
    const label = $("[data-copy-label]", button);
    button.classList.add("is-copied");
    if (label) label.textContent = t(copiedKey);
    window.clearTimeout(button._copyTimer);
    button._copyTimer = window.setTimeout(function () {
      button.classList.remove("is-copied");
      if (label) label.textContent = t(copyKey);
    }, 1700);
  }

  function initCopyButtons() {
    const tomlButton = $("[data-copy-toml]");
    if (tomlButton) {
      tomlButton.addEventListener("click", function () {
        copyText(currentTomlSnippet()).then(function () {
          markCopied(tomlButton, "toml.copy", "toml.copied");
        });
      });
    }

    const terminalButton = $("[data-copy-terminal]");
    if (terminalButton) {
      terminalButton.addEventListener("click", function () {
        copyText(TERMINAL_COMMANDS).then(function () {
          markCopied(terminalButton, "oss.terminal.copy", "oss.terminal.copied");
        });
      });
    }

    $$("[data-toml-tab]").forEach(function (button) {
      button.addEventListener("click", function () {
        setTomlTab(button.getAttribute("data-toml-tab"));
      });
    });

    renderToml();
  }

  /* ---------------------------------------------------------------------- */
  /* Compare → demo jumps                                                   */
  /* ---------------------------------------------------------------------- */

  function jumpToDemo(target, scene, focus) {
    if (!TARGETS[target]) return;
    if (scene && ["off", "auto", "dev", "daily", "minimal"].includes(scene)) state.demo.scene = scene;
    state.demo.target = target;
    state.demo.bypass = false;
    state.demo.query = "";
    state.demo.open = true;
    state.demo.pendingSearchFocus = focus === "search";
    setStageView("playground");
    updateTargetVisuals();
    updateSceneVisuals();
    updateBypassVisuals();
    renderDemoMenu();

    const stageShell = $(".stage-shell");
    const stage = $(".stage");
    if (stageShell) {
      stageShell.scrollIntoView({ behavior: reducedMotion.matches ? "auto" : "smooth", block: "start" });
    }
    if (stage) {
      stage.classList.remove("is-jumped");
      void stage.offsetWidth;
      stage.classList.add("is-jumped");
      window.setTimeout(function () { stage.classList.remove("is-jumped"); }, 1000);
    }
    showToast(t("toast.demoJump", { target: t(TARGETS[target].nameKey) }));

    if (focus === "search") {
      window.setTimeout(function () {
        const input = $(".menu-search");
        if (input) input.focus({ preventScroll: true });
      }, 620);
    }
  }

  function initDemoJumps() {
    $$("[data-demo-target]").forEach(function (button) {
      button.addEventListener("click", function () {
        jumpToDemo(
          button.getAttribute("data-demo-target"),
          button.getAttribute("data-demo-scene"),
          button.getAttribute("data-demo-focus")
        );
      });
    });
  }

  /* ---------------------------------------------------------------------- */
  /* Boot                                                                   */
  /* ---------------------------------------------------------------------- */

  function initControls() {
    const themeButton = $("[data-theme-toggle]");
    if (themeButton) themeButton.addEventListener("click", cycleTheme);

    const langButton = $("[data-lang-toggle]");
    if (langButton) langButton.addEventListener("click", function () {
      setLanguage(state.lang === "zh" ? "en" : "zh", true);
    });

    if (window.matchMedia) {
      const lightScheme = window.matchMedia("(prefers-color-scheme: light)");
      const onChange = function () {
        if (state.themePref === "auto") applyTheme(false);
      };
      if (lightScheme.addEventListener) lightScheme.addEventListener("change", onChange);
      else if (lightScheme.addListener) lightScheme.addListener(onChange);
    }
  }

  function init() {
    state.lang = detectLanguage();
    state.themePref = detectThemePreference();
    state.accent = /^#[0-9a-f]{6}$/i.test(storage.get("arem-accent") || "") ? storage.get("arem-accent") : null;
    const year = $("[data-year]");
    if (year) year.textContent = String(new Date().getFullYear());

    applyTheme(false);
    applyStaticTranslations();
    initControls();
    initNavigation();
    initStageTabs();
    initDemo();
    initBenchmark();
    initBento();
    initCopyButtons();
    initDemoJumps();

    if (state.accent) applyAccentState(state.accent, false);
    setStudioCallout(0);
  }

  function boot() {
    if (!DATA) {
      DATA = window.AREM_I18N || null;
      window.setTimeout(boot, 16);
      return;
    }
    init();
  }

  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", boot, { once: true });
  else boot();
})();
