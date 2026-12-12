//! Context captured by Explorer and reusable previews for the studio.

use serde::{Deserialize, Serialize};

use crate::config::{TargetKind, UiLocale};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MenuIconData {
    pub width: u32,
    pub height: u32,
    /// Base64-encoded straight RGBA8 pixels (`width * height * 4` bytes).
    pub rgba_base64: String,
}

impl MenuIconData {
    pub fn from_rgba(width: u32, height: u32, rgba: &[u8]) -> Option<Self> {
        let expected = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        if width == 0 || height == 0 || rgba.len() != expected {
            return None;
        }
        Some(Self {
            width,
            height,
            rgba_base64: encode_base64(rgba),
        })
    }

    pub fn decode_rgba(&self) -> Option<Vec<u8>> {
        if self.width == 0 || self.height == 0 {
            return None;
        }
        let expected = (self.width as usize)
            .checked_mul(self.height as usize)?
            .checked_mul(4)?;
        let bytes = decode_base64(&self.rgba_base64)?;
        (bytes.len() == expected).then_some(bytes)
    }
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let bytes = input.as_bytes();
    let (blocks, remainder) = bytes.as_chunks::<4>();
    if !remainder.is_empty() {
        return None;
    }
    let val = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity(blocks.len() * 3);
    let mut chunks = blocks.iter();
    while let Some(chunk) = chunks.next() {
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        out.push((a << 2) | (b >> 4));
        if chunk[2] == b'=' {
            return (chunk[3] == b'=' && b & 0x0f == 0 && chunks.next().is_none()).then_some(out);
        }
        let c = val(chunk[2])?;
        out.push((b << 4) | (c >> 2));
        if chunk[3] == b'=' {
            return (c & 0x03 == 0 && chunks.next().is_none()).then_some(out);
        }
        let d = val(chunk[3])?;
        out.push((c << 6) | d);
    }
    Some(out)
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MenuContext {
    pub targets: Vec<TargetKind>,
    pub paths: Vec<String>,
    /// The folder in which Explorer opened the menu, including background clicks.
    pub directory: Option<String>,
    pub cursor_x: i32,
    pub cursor_y: i32,
    pub shift_down: bool,
    pub ctrl_down: bool,
    pub alt_down: bool,
    pub win_down: bool,
    pub source_process: String,
    /// Class of the top-level owner window, empty when unavailable.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub window_class: String,
    pub native_items: Vec<NativeMenuItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capture: Option<Box<MenuCaptureStats>>,
}

/// Optional diagnostics from the Explorer side. No file names or menu titles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MenuCaptureStats {
    pub probe_us: u64,
    pub total_us: u64,
    pub icons_us: u64,
    pub sent_unix_us: u64,
    pub initialized_submenus: u32,
    pub nilesoft_loaded: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeMenuItem {
    /// An original root submenu whose contents can be requested on the same pipe.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deferred: bool,
    pub command_id: u32,
    pub title: String,
    pub raw_title: String,
    pub verb: Option<String>,
    pub enabled: bool,
    pub checked: bool,
    pub is_separator: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<NativeMenuItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_rgba: Option<MenuIconData>,
}

impl Default for NativeMenuItem {
    fn default() -> Self {
        Self {
            deferred: false,
            command_id: 0,
            title: String::new(),
            raw_title: String::new(),
            verb: None,
            enabled: true,
            checked: false,
            is_separator: false,
            children: Vec::new(),
            icon_rgba: None,
        }
    }
}

pub fn strip_mnemonic(raw: &str) -> String {
    let mut chars = raw.chars().peekable();
    let mut result = String::with_capacity(raw.len());
    while let Some(ch) = chars.next() {
        if ch != '&' || chars.next_if_eq(&'&').is_some() {
            result.push(ch);
        }
    }
    result
}

/// Decode Win32 mnemonic escapes only on the raw label. A display title
/// already has literal ampersands (e.g. "R&D") and must not be decoded twice.
pub fn native_display_title(raw: &str) -> String {
    strip_mnemonic(label(raw))
}

fn label(title: &str) -> &str {
    title.split(['\t', '\x08']).next().unwrap_or_default()
}

impl NativeMenuItem {
    pub(crate) fn explicit_verb(&self) -> Option<&str> {
        self.verb
            .as_deref()
            .map(verb_name)
            .filter(|v| !v.is_empty())
    }

    /// Use the supplied identity first, then the same exact label lookup as HMENU.
    pub fn effective_verb(&self) -> Option<&str> {
        self.explicit_verb()
            .or_else(|| infer_verb(&self.display_title()))
    }

    pub fn is_command(&self) -> bool {
        !self.is_separator
            && !self.deferred
            && self.children.is_empty()
            && !matches!(self.command_id, 0 | u32::MAX)
    }

    /// The reply carries only a numeric ID, so inspect the whole captured
    /// tree, including disabled rows and branches hidden by display rules.
    pub fn unique_command_id(items: &[Self], id: u32) -> bool {
        fn count(items: &[NativeMenuItem], id: u32) -> usize {
            items
                .iter()
                .map(|item| {
                    usize::from(item.command_id == id && item.is_command())
                        + count(&item.children, id)
                })
                .sum()
        }
        count(items, id) == 1
    }

    pub fn display_title(&self) -> String {
        if self.title.is_empty() {
            native_display_title(&self.raw_title)
        } else {
            label(&self.title).to_owned()
        }
    }
}

pub(crate) fn verb_name(verb: &str) -> &str {
    label(verb).trim()
}

/// For matching only. Keep the original text for display and HMENU validation.
pub fn native_title_key(title: &str) -> String {
    fn trim_suffix(text: &str) -> &str {
        text.trim_end().trim_end_matches(['.', '…']).trim_end()
    }
    let title = trim_suffix(label(title).trim_start());
    for (open, close) in [('(', ')'), ('（', '）')] {
        if let Some((base, key)) = title.strip_suffix(close).and_then(|s| s.rsplit_once(open))
            && matches!(key.trim().strip_prefix('&').unwrap_or(key.trim()).as_bytes(), [key] if key.is_ascii_alphabetic())
        {
            return trim_suffix(base).to_lowercase();
        }
    }
    title.to_lowercase()
}

/// Stable Arem rule keys inferred from exact localized HMENU labels. Some
/// keys have historical names (e.g. eye for View). Never invoke by these
/// guesses, or infer a command from its shortcut or a substring.
pub fn infer_verb(display_title: &str) -> Option<&'static str> {
    Some(match native_title_key(display_title).as_str() {
        "cut" | "剪切" | "剪下" | "切り取り" | "잘라내기" | "ausschneiden" | "couper"
        | "cortar" | "recortar" | "taglia" | "вырезать" => "cut",
        "copy"
        | "复制"
        | "複製"
        | "コピー"
        | "복사"
        | "kopieren"
        | "copier"
        | "copiar"
        | "copia"
        | "копировать" => "copy",
        "paste" | "粘贴" | "黏贴" | "貼上" | "黏貼" | "貼り付け" | "붙여넣기" | "einfügen"
        | "coller" | "pegar" | "colar" | "incolla" | "вставить" => "paste",
        "rename"
        | "重命名"
        | "重新命名"
        | "更名"
        | "名前の変更"
        | "이름 바꾸기"
        | "umbenennen"
        | "renommer"
        | "cambiar nombre"
        | "renomear"
        | "rinomina"
        | "переименовать" => "rename",
        "delete" | "删除" | "刪除" | "削除" | "삭제" | "löschen" | "supprimer" | "eliminar"
        | "excluir" | "elimina" | "удалить" => "delete",
        "properties" | "属性" | "屬性" | "內容" | "プロパティ" | "속성" | "eigenschaften"
        | "propriétés" | "propiedades" | "propriedades" | "proprietà" | "свойства" => {
            "properties"
        }
        "open" | "開く" | "열기" | "öffnen" | "ouvrir" | "abrir" | "apri" | "открыть" | "打开"
        | "打開" | "開啟" => "open",
        "send to" | "送る" | "보내기" | "senden an" | "envoyer vers" | "enviar a"
        | "enviar para" | "invia a" | "отправить" | "发送到" | "發送到" | "傳送到" => {
            "sendto"
        }
        "new" | "新建" | "新增" => "new",
        "open with"
        | "プログラムから開く"
        | "연결 프로그램"
        | "öffnen mit"
        | "ouvrir avec"
        | "abrir con"
        | "abrir com"
        | "apri con"
        | "открыть с помощью"
        | "打开方式"
        | "打開方式"
        | "開啟方式" => "openwith",
        "open in terminal"
        | "在终端中打开"
        | "在終端機中開啟"
        | "ターミナルで開く"
        | "터미널에서 열기"
        | "in terminal öffnen"
        | "ouvrir dans le terminal"
        | "abrir en terminal"
        | "abrir no terminal"
        | "apri nel terminale"
        | "открыть в терминале" => "OpenInTerminal",
        "open file location" | "打开文件所在的位置" | "打开文件位置" | "開啟檔案位置" => {
            "openlocation"
        }
        "open in new tab" | "open in a new tab" | "在新选项卡中打开" | "在新索引標籤中開啟" => {
            "opennewtab"
        }
        "open in new window" | "open in a new window" | "在新窗口中打开" | "在新視窗中開啟" => {
            "opennewwindow"
        }
        "run as administrator" | "以管理员身份运行" | "以系統管理員身分執行" => {
            "runas"
        }
        "copy as path" | "复制文件地址" | "复制为路径" | "複製為路徑" => {
            "copyaspath"
        }
        "pin to quick access"
        | "固定到快速访问"
        | "固定到“快速访问”"
        | "釘選到快速存取"
        | "釘選到「快速存取」" => "pintohome",
        "unpin from quick access"
        | "从快速访问取消固定"
        | "从快速访问中取消固定"
        | "從快速存取取消釘選" => "unpinfromhome",
        "add to favorites"
        | "add to favourites"
        | "添加到收藏夹"
        | "添加到“收藏夹”"
        | "加入我的最愛" => "addtofavorites",
        "remove from favorites"
        | "remove from favourites"
        | "从收藏夹中删除"
        | "从收藏夹中移除"
        | "從我的最愛移除" => "removefromfavorites",
        "create shortcut" | "创建快捷方式" | "建立捷徑" => "link",
        "restore previous versions" | "还原以前的版本" | "還原舊版" => "restore",
        "share" | "共享" | "分享" | "共用" => "share",
        "give access to" | "授予访问权限" | "授與存取權" | "授與存取權限" => {
            "giveaccessto"
        }
        "compress to zip file" | "压缩为 zip 文件" | "壓縮成 zip 檔案" => "compresszip",
        "include in library" | "包含到库中" | "包含至媒體櫃" => "includeinlibrary",
        "customize this folder" | "自定义此文件夹" | "自訂此資料夾" => {
            "customizefolder"
        }
        "cast to device" | "播放到设备" => "casttodevice",
        "print" | "打印" | "列印" => "print",
        "set as desktop background" | "设置为桌面背景" | "設成桌面背景" => {
            "setasdesktopbackground"
        }
        "rotate left" | "向左旋转" | "向左旋轉" => "rotateleft",
        "rotate right" | "向右旋转" | "向右旋轉" => "rotateright",
        "map network drive" | "映射网络驱动器" | "連線網路磁碟機" => {
            "mapnetworkdrive"
        }
        "disconnect network drive" | "断开网络驱动器的连接" | "中斷網路磁碟機" => {
            "disconnectnetworkdrive"
        }
        "format" | "格式化" => "format",
        "eject" | "弹出" => "eject",
        "troubleshoot compatibility" | "兼容性疑难解答" | "相容性疑難排解" => {
            "wrench"
        }
        "refresh" | "刷新" | "重新整理" => "refresh",
        "view" | "查看" | "檢視" => "eye",
        "sort by" | "排序方式" | "排序依據" => "sortby",
        "group by" | "分组依据" | "群組依據" => "groupby",
        _ => return None,
    })
}

// Illustrative command IDs are independent of the IDs Explorer assigns on a live menu.
fn item(command_id: u32, raw_title: &str) -> NativeMenuItem {
    let title = native_display_title(raw_title);
    NativeMenuItem {
        command_id,
        verb: infer_verb(&title).map(str::to_owned),
        title,
        raw_title: raw_title.into(),
        ..NativeMenuItem::default()
    }
}

fn submenu(raw_title: &str, children: Vec<NativeMenuItem>) -> NativeMenuItem {
    NativeMenuItem {
        children,
        ..item(0, raw_title)
    }
}

fn separator() -> NativeMenuItem {
    NativeMenuItem {
        enabled: false,
        is_separator: true,
        ..NativeMenuItem::default()
    }
}

fn preview_title(locale: UiLocale) -> impl Fn(&'static str, &'static str) -> &'static str {
    move |english, chinese| match locale {
        UiLocale::ZhCn => chinese,
        UiLocale::EnUs => english,
    }
}

fn file_operations(locale: UiLocale, can_rename: bool) -> Vec<NativeMenuItem> {
    let title = preview_title(locale);
    let mut items = vec![
        item(0x1020, title("Cu&t\tCtrl+X", "剪切(&T)\tCtrl+X")),
        item(0x1021, title("&Copy\tCtrl+C", "复制(&C)\tCtrl+C")),
    ];
    if can_rename {
        items.push(item(0x1022, title("Rena&me\tF2", "重命名(&M)\tF2")));
    }
    items.extend([
        item(0x1023, title("&Delete\tDel", "删除(&D)\tDel")),
        separator(),
        item(
            0x1024,
            title("P&roperties\tAlt+Enter", "属性(&R)\tAlt+Enter"),
        ),
    ]);
    items
}

fn copy_as_path(locale: UiLocale) -> NativeMenuItem {
    item(
        0x1016,
        preview_title(locale)(
            "Copy as pat&h\tCtrl+Shift+C",
            "复制文件地址(&A)\tCtrl+Shift+C",
        ),
    )
}

impl MenuContext {
    fn sample(directory: &str, targets: Vec<TargetKind>, paths: Vec<String>) -> Self {
        Self {
            directory: Some(directory.into()),
            targets,
            paths,
            cursor_x: 760,
            cursor_y: 440,
            source_process: "explorer.exe".into(),
            ..Self::default()
        }
    }

    pub fn sample_file() -> Self {
        Self::sample_file_for(UiLocale::EnUs)
    }

    pub fn sample_folder() -> Self {
        Self::sample_folder_for(UiLocale::EnUs)
    }

    pub fn sample_background() -> Self {
        Self::sample_background_for(UiLocale::EnUs)
    }

    pub fn sample_multi_select() -> Self {
        Self::sample_multi_select_for(UiLocale::EnUs)
    }

    pub fn sample_shift_file() -> Self {
        Self::sample_shift_file_for(UiLocale::EnUs)
    }

    pub fn sample_file_for(locale: UiLocale) -> Self {
        let title = preview_title(locale);
        let directory = r"C:\Users\Alex\Projects\Arem Studio";
        let mut ctx = Self::sample(
            directory,
            vec![TargetKind::File],
            vec![format!(r"{directory}\main.rs")],
        );
        ctx.native_items = vec![
            item(0x1000, title("&Open", "打开(&O)")),
            submenu(
                title("Open &with", "打开方式(&H)"),
                vec![
                    item(0x1001, "Visual Studio Code"),
                    item(0x1002, title("Notepad", "记事本")),
                    separator(),
                    item(0x1003, title("Choose another app", "选择其他应用")),
                ],
            ),
            item(0x1004, title("&Share", "共享")),
            item(0x1018, title("Add to Favorites", "添加到收藏夹")),
            item(0x1005, title("Compress to ZIP file", "压缩为 ZIP 文件")),
            submenu(
                title("Se&nd to", "发送到(&N)"),
                vec![
                    item(
                        0x1006,
                        title("Compressed (zipped) folder", "压缩(zipped)文件夹"),
                    ),
                    item(0x1007, title("Desktop (create shortcut)", "桌面快捷方式")),
                    item(0x1008, title("Documents", "文档")),
                ],
            ),
            separator(),
        ];
        ctx.native_items.extend(file_operations(locale, true));
        ctx
    }

    pub fn sample_folder_for(locale: UiLocale) -> Self {
        let title = preview_title(locale);
        let directory = r"C:\Users\Alex\Projects";
        let mut ctx = Self::sample(
            directory,
            vec![TargetKind::Directory],
            vec![format!(r"{directory}\Arem Studio")],
        );
        ctx.native_items = vec![
            item(0x1000, title("&Open", "打开(&O)")),
            item(0x1009, title("Open in new &tab", "在新选项卡中打开(&T)")),
            item(0x100A, title("Open in new &window", "在新窗口中打开(&W)")),
            item(0x100B, title("Pin to Quick access", "固定到快速访问")),
            item(0x100C, title("Open in Terminal", "在终端中打开")),
            separator(),
        ];
        ctx.native_items.extend(file_operations(locale, true));
        ctx
    }

    pub fn sample_background_for(locale: UiLocale) -> Self {
        let title = preview_title(locale);
        let directory = r"C:\Users\Alex\Projects\Arem Studio";
        let mut ctx = Self::sample(directory, vec![TargetKind::Background], Vec::new());
        ctx.native_items = vec![
            submenu(
                title("&View", "查看(&V)"),
                vec![
                    item(0x100D, title("&Large icons", "大图标")),
                    NativeMenuItem {
                        checked: true,
                        ..item(0x100E, title("&Details", "详细信息"))
                    },
                ],
            ),
            submenu(
                title("Sort &by", "排序方式(&O)"),
                vec![
                    item(0x100F, title("&Name", "名称")),
                    item(0x1010, title("Date modified", "修改日期")),
                ],
            ),
            item(0x1011, title("R&efresh", "刷新(&E)")),
            separator(),
            NativeMenuItem {
                enabled: false,
                ..item(0x1012, title("&Paste\tCtrl+V", "粘贴(&P)\tCtrl+V"))
            },
            submenu(
                title("Ne&w", "新建(&W)"),
                vec![
                    item(0x1013, title("&Folder", "文件夹")),
                    item(0x1014, title("&Shortcut", "快捷方式")),
                    item(0x1015, title("Text Document", "文本文档")),
                ],
            ),
            item(0x100C, title("Open in Terminal", "在终端中打开")),
            separator(),
            item(0x1024, title("P&roperties", "属性(&R)")),
        ];
        ctx
    }

    pub fn sample_multi_select_for(locale: UiLocale) -> Self {
        let title = preview_title(locale);
        let directory = r"C:\Users\Alex\Projects\Arem Studio";
        let mut ctx = Self::sample(
            directory,
            vec![TargetKind::File, TargetKind::Multiple],
            vec![
                format!(r"{directory}\main.rs"),
                format!(r"{directory}\Cargo.toml"),
            ],
        );
        ctx.native_items = vec![
            item(0x1004, title("&Share", "共享")),
            item(0x1005, title("Compress to ZIP file", "压缩为 ZIP 文件")),
            copy_as_path(locale),
            separator(),
        ];
        ctx.native_items.extend(file_operations(locale, false));
        ctx
    }

    pub fn sample_shift_file_for(locale: UiLocale) -> Self {
        let title = preview_title(locale);
        let mut ctx = Self::sample_file_for(locale);
        ctx.shift_down = true;
        ctx.native_items.insert(2, copy_as_path(locale));
        ctx.native_items
            .insert(3, item(0x1017, title("Edit in &Notepad", "用记事本编辑")));
        ctx
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_accelerators_and_preserves_literal_ampersands() {
        assert_eq!(
            strip_mnemonic("&Open && Edit\tCtrl+O"),
            "Open & Edit\tCtrl+O"
        );
        assert_eq!(strip_mnemonic("剪&切(&T) &&&More&"), "剪切(T) &More");
    }

    #[test]
    fn localized_rule_keys_distinguish_related_actions() {
        for (verb, english, chinese) in [
            ("opennewtab", "Open in new tab", "在新选项卡中打开(T)"),
            ("opennewwindow", "Open in new window", "在新窗口中打开(W)"),
            ("share", "Share…", "共享"),
            ("giveaccessto", "Give access to", "授予访问权限(G)"),
            ("pintohome", "Pin to Quick access", "固定到“快速访问”"),
            (
                "unpinfromhome",
                "Unpin from Quick access",
                "从快速访问取消固定",
            ),
            ("addtofavorites", "Add to Favorites", "添加到收藏夹"),
            (
                "removefromfavorites",
                "Remove from Favorites",
                "从收藏夹中移除",
            ),
            ("sortby", "Sort by", "排序方式(O)"),
            ("groupby", "Group by", "分组依据(P)"),
            ("compresszip", "Compress to ZIP file", "压缩为 ZIP 文件"),
            ("rotateleft", "Rotate left", "向左旋转"),
            ("rotateright", "Rotate right", "向右旋转"),
        ] {
            for title in [english, chinese] {
                assert_eq!(infer_verb(title), Some(verb), "{title}");
            }
        }
        for title in [
            "Share via Bluetooth",
            "共享到",
            "Quick access",
            "Favorites",
            "Print preview",
        ] {
            assert_eq!(infer_verb(title), None, "{title}");
        }
    }

    #[test]
    fn chinese_previews_include_localized_submenus_and_selection_commands() {
        let file = MenuContext::sample_file_for(UiLocale::ZhCn);
        assert_eq!(file.native_items[0].raw_title, "打开(&O)");
        let open_with = &file.native_items[1];
        assert_eq!(open_with.raw_title, "打开方式(&H)");
        assert_eq!(
            open_with
                .children
                .iter()
                .filter(|item| !item.is_separator)
                .map(|item| item.title.as_str())
                .collect::<Vec<_>>(),
            ["Visual Studio Code", "记事本", "选择其他应用"],
        );

        let background = MenuContext::sample_background_for(UiLocale::ZhCn);
        let view = &background.native_items[0];
        assert_eq!(view.raw_title, "查看(&V)");
        assert_eq!(view.children[1].title, "详细信息");
        assert!(view.children[1].checked);
        assert!(
            background
                .native_items
                .iter()
                .any(|item| { item.raw_title == "粘贴(&P)\tCtrl+V" && !item.enabled })
        );

        let shifted = MenuContext::sample_shift_file_for(UiLocale::ZhCn);
        assert!(shifted.shift_down);
        let multi = MenuContext::sample_multi_select_for(UiLocale::ZhCn);
        assert_eq!(multi.paths.len(), 2);
        for context in [shifted, multi] {
            assert!(context.native_items.iter().any(|item| {
                item.raw_title == "复制文件地址(&A)\tCtrl+Shift+C"
                    && item.verb.as_deref() == Some("copyaspath")
            }));
        }
    }

    #[test]
    fn ipc_preserves_exclusions_without_treating_selected_paths_as_the_host() {
        let behavior = crate::BehaviorConfig {
            excluded_processes: vec!["skip.exe".into()],
            excluded_window_classes: vec!["WorkerW".into()],
            ..crate::BehaviorConfig::default()
        };
        for (process, class, excluded) in [
            ("explorer.exe", "CabinetWClass", false),
            ("explorer.exe", "WorkerW", true),
            (r"C:\Tools\Skip.exe", "CabinetWClass", true),
            ("explorer.exe", "", false),
        ] {
            let context = MenuContext {
                source_process: process.into(),
                window_class: class.into(),
                paths: vec![r"\\server\WorkerW\skip.exe".into()],
                targets: vec![TargetKind::File],
                ..MenuContext::default()
            };
            let request = crate::IpcRequest::ShowContextMenu {
                request_id: 9,
                context,
            };
            let mut frame = Vec::new();
            crate::write_frame(&mut frame, &request).unwrap();
            let crate::IpcRequest::ShowContextMenu { context, .. } =
                crate::read_frame(frame.as_slice()).unwrap()
            else {
                panic!("expected menu request");
            };
            assert_eq!(behavior.excludes(&context), excluded, "{process} / {class}");
        }
    }

    #[test]
    fn menu_icon_rgba_round_trips_each_base64_padding_length() {
        let pixels = [0, 127, 128, 255, 0, 255, 10, 4, 5, 6, 7, 8];
        for height in 1..=3 {
            let rgba = &pixels[..height as usize * 4];
            let icon = MenuIconData::from_rgba(1, height, rgba).unwrap();
            assert_eq!((icon.width, icon.height), (1, height));
            assert_eq!(icon.decode_rgba().as_deref(), Some(rgba));
        }
    }

    #[test]
    fn menu_icon_rejects_invalid_dimensions_and_rgba() {
        assert!(MenuIconData::from_rgba(0, 1, &[]).is_none());
        assert!(MenuIconData::from_rgba(1, 0, &[]).is_none());
        assert!(MenuIconData::from_rgba(u32::MAX, u32::MAX, &[]).is_none());
        assert!(MenuIconData::from_rgba(1, 1, &[0; 3]).is_none());
        assert!(MenuIconData::from_rgba(1, 1, &[0; 5]).is_none());

        for (width, height, encoded) in [
            (0, 1, ""),
            (1, 0, ""),
            (u32::MAX, u32::MAX, ""),
            (2, 1, "AAAAAA=="),
            (1, 1, "AAAAAA="),
            (1, 1, "AAAA!A=="),
            (1, 1, "AAAAAA=A"),
            (1, 1, "AA==AAAA"),
            (1, 1, "AAA=AAA="),
            (1, 1, "AAAAAB=="),
        ] {
            let icon = MenuIconData {
                width,
                height,
                rgba_base64: encoded.into(),
            };
            assert!(icon.decode_rgba().is_none(), "{icon:?}");
        }
    }
}
