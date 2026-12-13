//! Arem's stable rule keys and presentation metadata. HMENU captions are
//! hints only. A match never supplies an ID or authorizes invoking a command.

use std::collections::HashMap;
use std::sync::LazyLock;

use super::{UiLocale, native_title_key, verb_name};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NativeCategory {
    Clipboard,
    File,
    Open,
    Organize,
    Archive,
    Sharing,
    Media,
    Background,
    Drive,
    Virtual,
}

impl NativeCategory {
    pub fn label(self, locale: UiLocale) -> &'static str {
        let (en, zh) = match self {
            Self::Clipboard => ("Clipboard", "剪贴板"),
            Self::File => ("File actions", "文件操作"),
            Self::Open => ("Open and run", "打开与运行"),
            Self::Organize => ("Organize and pin", "整理与固定"),
            Self::Archive => ("Archives", "压缩与解压"),
            Self::Sharing => ("Sharing and cloud", "共享与云存储"),
            Self::Media => ("Media", "媒体"),
            Self::Background => ("View and desktop", "视图与桌面"),
            Self::Drive => ("Drives and network", "驱动器与网络"),
            Self::Virtual => ("This PC and Recycle Bin", "此电脑与回收站"),
        };
        match locale {
            UiLocale::EnUs => en,
            UiLocale::ZhCn => zh,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NativeCommand {
    /// Stable Arem verb, including historical spellings such as "eye" for View.
    pub verb: &'static str,
    pub category: NativeCategory,
    pub icon: &'static str,
    /// Additional exact display captions, separate from the two Studio labels.
    pub aliases: &'static [&'static str],
    en: &'static str,
    zh: &'static str,
}

impl NativeCommand {
    pub fn label(&self, locale: UiLocale) -> &'static str {
        match locale {
            UiLocale::EnUs => self.en,
            UiLocale::ZhCn => self.zh,
        }
    }

    pub fn labels(&self) -> impl Iterator<Item = &'static str> {
        [self.en, self.zh]
            .into_iter()
            .chain(self.aliases.iter().copied())
    }
}

/// Look up an explicit rule key. Unknown extension verbs stay opaque.
pub fn native_command(verb: &str) -> Option<&'static NativeCommand> {
    let verb = verb_name(verb);
    NATIVE_COMMANDS
        .iter()
        .chain(CHILD_COMMANDS.iter().map(|(_, command)| command))
        .find(|cmd| cmd.verb.eq_ignore_ascii_case(verb))
}

/// Some labels ("Name", "Folder") are too generic outside their own submenu.
/// They may select display rules, but are never guessed for quick-action dispatch.
pub fn native_child_command(parent: &str, title: &str) -> Option<&'static NativeCommand> {
    static INDEX: LazyLock<HashMap<String, HashMap<String, &NativeCommand>>> =
        LazyLock::new(|| {
            let mut index = HashMap::new();
            for (parent, command) in CHILD_COMMANDS {
                let labels = index.entry(parent.to_string()).or_insert_with(HashMap::new);
                for label in command.labels() {
                    labels.insert(native_title_key(label), command);
                }
            }
            index
        });
    INDEX
        .get(&parent.to_ascii_lowercase())?
        .get(&native_title_key(title))
        .copied()
}

/// Match a decoded display label exactly. Never infer from shortcuts, numeric
/// IDs or fragments. Keep title and verb namespaces separate: "Restore" in
/// the Recycle Bin is distinct from the historical "restore" rule key.
pub fn native_command_by_title(display_title: &str) -> Option<&'static NativeCommand> {
    static BY_TITLE: LazyLock<HashMap<String, Option<&NativeCommand>>> = LazyLock::new(|| {
        let mut index = HashMap::new();
        for command in NATIVE_COMMANDS {
            for label in command.labels() {
                index
                    .entry(native_title_key(label))
                    .and_modify(|entry| *entry = None)
                    .or_insert(Some(command));
            }
        }
        index
    });
    BY_TITLE
        .get(&native_title_key(display_title))
        .copied()
        .flatten()
}

const fn command(
    category: NativeCategory,
    verb: &'static str,
    icon: &'static str,
    en: &'static str,
    zh: &'static str,
    aliases: &'static [&'static str],
) -> NativeCommand {
    NativeCommand {
        category,
        verb,
        icon,
        en,
        zh,
        aliases,
    }
}

use NativeCategory::*;

/// Shared by Explorer capture, rule matching, Studio and semantic icon lookup.
#[rustfmt::skip]
pub static NATIVE_COMMANDS: &[NativeCommand] = &[
    command(Clipboard, "cut", "scissors", "Cut", "剪切", &[
        "剪下", "切り取り", "잘라내기", "ausschneiden", "couper", "cortar", "recortar", "taglia", "вырезать",
    ]),
    command(Clipboard, "copy", "copy", "Copy", "复制", &[
        "複製", "コピー", "복사", "kopieren", "copier", "copiar", "copia", "копировать",
    ]),
    command(Clipboard, "paste", "clipboard", "Paste", "粘贴", &[
        "黏贴", "貼上", "黏貼", "貼り付け", "붙여넣기", "einfügen", "coller", "pegar", "colar", "incolla", "вставить",
    ]),
    command(Clipboard, "pastelink", "link", "Paste shortcut", "粘贴快捷方式", &[
        "貼上捷徑", "Paste as shortcut", "ショートカットの貼り付け",
    ]),
    command(Clipboard, "copyaspath", "copy", "Copy as path", "复制文件地址", &[
        "复制为路径", "複製為路徑", "パスのコピー", "Als Pfad kopieren", "Copier en tant que chemin d’accès",
    ]),

    command(File, "rename", "edit", "Rename", "重命名", &[
        "重新命名", "更名", "名前の変更", "이름 바꾸기", "umbenennen", "renommer", "cambiar nombre", "renomear", "rinomina", "переименовать",
    ]),
    command(File, "delete", "trash", "Delete", "删除", &[
        "刪除", "削除", "삭제", "löschen", "supprimer", "eliminar", "excluir", "elimina", "удалить",
    ]),
    command(File, "properties", "info", "Properties", "属性", &[
        "屬性", "內容", "プロパティ", "속성", "eigenschaften", "propriétés", "propiedades", "propriedades", "proprietà", "свойства",
    ]),
    command(File, "link", "link", "Create shortcut", "创建快捷方式", &["建立捷徑", "ショートカットの作成", "Verknüpfung erstellen"]),
    command(File, "new", "plus", "New", "新建", &[
        "新增", "新規作成", "새로 만들기", "Neu", "Nouveau", "Nuevo", "Novo", "Nuovo", "Создать",
    ]),
    command(File, "newfolder", "folder-plus", "New folder", "新建文件夹", &["新增資料夾", "新しいフォルダー"]),
    command(File, "sendto", "folder", "Send to", "发送到", &[
        "送る", "보내기", "senden an", "envoyer vers", "enviar a", "enviar para", "invia a", "отправить", "發送到", "傳送到",
    ]),
    command(File, "restore", "refresh", "Restore previous versions", "还原以前的版本", &["還原舊版", "以前のバージョンの復元"]),
    command(File, "edit", "edit", "Edit", "编辑", &["編輯", "編集", "Bearbeiten", "Modifier"]),
    command(File, "editinnotepad", "edit", "Edit in Notepad", "用记事本编辑", &[
        "使用记事本编辑", "在记事本中编辑", "使用記事本編輯", "メモ帳で編集",
    ]),
    command(File, "print", "printer", "Print", "打印", &["列印", "印刷", "Drucken", "Imprimer"]),
    command(File, "undo", "undo", "Undo", "撤销", &["復原"]),
    command(File, "redo", "redo", "Redo", "重做", &["やり直し"]),
    command(File, "copytofolder", "copy", "Copy to folder", "复制到文件夹", &["複製到資料夾"]),
    command(File, "movetofolder", "folder", "Move to folder", "移动到文件夹", &["移動到資料夾"]),
    command(File, "deletepermanently", "trash", "Delete permanently", "永久删除", &["永久刪除"]),
    command(File, "scanwithdefender", "shield", "Scan with Microsoft Defender", "使用 Microsoft Defender 扫描", &[
        "Scan with Windows Defender", "使用 Windows Defender 扫描", "使用 Microsoft Defender 掃描",
    ]),

    command(Open, "open", "folder-open", "Open", "打开", &[
        "開く", "열기", "öffnen", "ouvrir", "abrir", "apri", "открыть", "打開", "開啟",
    ]),
    command(Open, "openwith", "windows", "Open with", "打开方式", &[
        "プログラムから開く", "연결 프로그램", "öffnen mit", "ouvrir avec", "abrir con", "abrir com", "apri con", "открыть с помощью", "打開方式", "開啟方式",
    ]),
    command(Open, "chooseanotherapp", "windows", "Choose another app", "选择其他应用", &["選擇其他應用程式", "別のアプリを選択"]),
    command(Open, "openlocation", "folder-open", "Open file location", "打开文件所在的位置", &[
        "打开文件位置", "開啟檔案位置", "ファイルの場所を開く", "Dateipfad öffnen",
    ]),
    command(Open, "openfolderlocation", "folder-open", "Open folder location", "打开文件夹位置", &[
        "開啟資料夾位置", "打开文件夹所在的位置",
    ]),
    command(Open, "opennewtab", "folder-open", "Open in new tab", "在新选项卡中打开", &[
        "open in a new tab", "在新索引標籤中開啟", "新しいタブで開く", "In neuer Registerkarte öffnen",
    ]),
    command(Open, "opennewwindow", "folder-open", "Open in new window", "在新窗口中打开", &[
        "open in a new window", "在新視窗中開啟", "新しいウィンドウで開く", "In neuem Fenster öffnen",
    ]),
    command(Open, "OpenInTerminal", "terminal", "Open in Terminal", "在终端中打开", &[
        "在終端機中開啟", "ターミナルで開く", "터미널에서 열기", "in terminal öffnen", "ouvrir dans le terminal", "abrir en terminal", "abrir no terminal", "apri nel terminale", "открыть в терминале", "Open in Windows Terminal", "在 Windows 终端中打开",
    ]),
    command(Open, "powershell", "terminal", "Open PowerShell window here", "在此处打开 PowerShell 窗口", &[
        "在這裡開啟 PowerShell 視窗",
    ]),
    command(Open, "cmd", "terminal", "Open command window here", "在此处打开命令窗口", &["在這裡開啟命令視窗"]),
    command(Open, "runas", "shield", "Run as administrator", "以管理员身份运行", &[
        "以系統管理員身分執行", "管理者として実行", "Als Administrator ausführen",
    ]),
    command(Open, "runasuser", "user", "Run as different user", "以其他用户身份运行", &["以其他使用者身分執行", "別のユーザーとして実行"]),
    command(Open, "wrench", "wrench", "Troubleshoot compatibility", "兼容性疑难解答", &["相容性疑難排解"]),
    command(Open, "install", "download", "Install", "安装", &["安裝", "インストール"]),
    command(Open, "installallusers", "users", "Install for all users", "为所有用户安装", &["為所有使用者安裝"]),
    command(Open, "uninstall", "trash", "Uninstall", "卸载", &["解除安裝", "アンインストール"]),
    command(Open, "openasportable", "folder-open", "Open as portable device", "作为便携设备打开", &["以可攜式裝置開啟"]),
    command(Open, "openwithpowershell", "terminal", "Run with PowerShell", "使用 PowerShell 运行", &["用 PowerShell 运行", "使用 PowerShell 執行"]),
    command(Open, "runwithgraphics", "desktop", "Run with graphics processor", "用图形处理器运行", &["使用图形处理器运行"]),

    command(Organize, "pintohome", "star", "Pin to Quick access", "固定到快速访问", &[
        "固定到“快速访问”", "釘選到快速存取", "釘選到「快速存取」", "クイック アクセスにピン留めする",
    ]),
    command(Organize, "unpinfromhome", "star-off", "Unpin from Quick access", "从快速访问取消固定", &[
        "从快速访问中取消固定", "從快速存取取消釘選", "从“快速访问”取消固定", "从“快速访问”中取消固定", "從「快速存取」取消釘選",
    ]),
    command(Organize, "addtofavorites", "star", "Add to Favorites", "添加到收藏夹", &[
        "add to favourites", "添加到“收藏夹”", "加入我的最愛",
    ]),
    command(Organize, "removefromfavorites", "star-off", "Remove from Favorites", "从收藏夹中删除", &[
        "remove from favourites", "从收藏夹中移除", "從我的最愛移除", "从“收藏夹”中移除", "从“收藏夹”中删除",
    ]),
    command(Organize, "pinstart", "pin", "Pin to Start", "固定到“开始”屏幕", &[
        "固定到开始屏幕", "固定到“开始”菜单", "固定到开始菜单", "釘選到「開始」畫面", "釘選到 [開始] 畫面",
    ]),
    command(Organize, "unpinstart", "pin-off", "Unpin from Start", "从“开始”屏幕取消固定", &[
        "从开始屏幕取消固定", "从“开始”菜单取消固定", "从开始菜单取消固定", "從「開始」畫面取消釘選",
    ]),
    command(Organize, "taskbarpin", "pin", "Pin to taskbar", "固定到任务栏", &["釘選到工作列", "タスク バーにピン留めする"]),
    command(Organize, "taskbarunpin", "pin-off", "Unpin from taskbar", "从任务栏取消固定", &[
        "從工作列取消釘選", "タスク バーからピン留めを外す",
    ]),
    command(Organize, "includeinlibrary", "folder", "Include in library", "包含到库中", &["包含至媒體櫃"]),
    command(Organize, "customizefolder", "settings", "Customize this folder", "自定义此文件夹", &["自訂此資料夾"]),
    command(Organize, "removefromrecent", "trash", "Remove from Recent", "从最近使用的项目中删除", &[
        "从“最近使用的项目”中删除", "從最近使用的項目移除",
    ]),

    command(Archive, "compresszip", "archive", "Compress to ZIP file", "压缩为 ZIP 文件", &[
        "壓縮成 zip 檔案", "压缩为ZIP文件", "ZIP ファイルに圧縮する",
    ]),
    command(Archive, "compressto", "archive", "Compress to", "压缩到", &["壓縮成", "压缩为"]),
    command(Archive, "extractall", "archive-restore", "Extract All", "全部解压缩", &[
        "全部提取", "全部解压", "解壓縮全部", "全部解壓縮", "すべて展開", "Alle extrahieren", "Extraire tout",
    ]),

    command(Sharing, "share", "link", "Share", "共享", &[
        "分享", "共用", "共有", "공유", "Freigeben", "Partager", "Compartir",
    ]),
    command(Sharing, "giveaccessto", "users", "Give access to", "授予访问权限", &["授與存取權", "授與存取權限"]),
    command(Sharing, "removeaccess", "users", "Remove access", "删除访问权限", &["移除存取權"]),
    command(Sharing, "alwayskeepondevice", "download", "Always keep on this device", "始终保留在此设备上", &[
        "永遠保留在此裝置上",
    ]),
    command(Sharing, "freeupspace", "cloud", "Free up space", "释放空间", &["釋放空間"]),
    command(Sharing, "viewonline", "globe", "View online", "在线查看", &["線上檢視"]),
    command(Sharing, "versionhistory", "refresh", "Version history", "版本历史记录", &["版本历史", "版本歷程記錄"]),
    command(Sharing, "manageaccess", "users", "Manage access", "管理访问权限", &["管理存取權"]),
    command(Sharing, "copylink", "link", "Copy link", "复制链接", &["複製連結"]),

    command(Media, "casttodevice", "desktop", "Cast to Device", "播放到设备", &[]),
    command(Media, "setasdesktopbackground", "desktop", "Set as desktop background", "设置为桌面背景", &[
        "設成桌面背景", "デスクトップの背景として設定",
    ]),
    command(Media, "rotateleft", "rotate-ccw", "Rotate left", "向左旋转", &["向左旋轉", "左に回転"]),
    command(Media, "rotateright", "rotate-cw", "Rotate right", "向右旋转", &["向右旋轉", "右に回転"]),
    command(Media, "play", "play", "Play", "播放", &["再生"]),
    command(Media, "preview", "eye", "Preview", "预览", &["預覽", "プレビュー"]),
    command(Media, "slideshow", "eye", "Slide show", "幻灯片放映", &["Slideshow", "投影片放映"]),
    command(Media, "editwithpaint", "palette", "Edit with Paint", "使用画图编辑", &["用画图编辑", "在画图中编辑", "Edit in Paint"]),
    command(Media, "playwithwmp", "desktop", "Play with Windows Media Player", "使用 Windows Media Player 播放", &["用 Windows Media Player 播放"]),
    command(Media, "addtowmp", "plus", "Add to Windows Media Player list", "添加到 Windows Media Player 列表", &[]),

    command(Background, "refresh", "refresh", "Refresh", "刷新", &[
        "重新整理", "最新の情報に更新", "새로 고침", "Aktualisieren", "Actualiser", "Actualizar", "Atualizar", "Aggiorna", "Обновить",
    ]),
    command(Background, "eye", "eye", "View", "查看", &[
        "檢視", "表示", "보기", "Ansicht", "Affichage", "Ver", "Exibir", "Visualizza", "Вид",
    ]),
    command(Background, "sortby", "sort", "Sort by", "排序方式", &[
        "排序依據", "並べ替え", "정렬 기준", "Sortieren nach", "Trier par", "Ordenar por",
    ]),
    command(Background, "groupby", "group", "Group by", "分组依据", &[
        "群組依據", "グループで表示", "분류 방법", "Gruppieren nach", "Regrouper par", "Agrupar por",
    ]),
    command(Background, "displaysettings", "desktop", "Display settings", "显示设置", &[
        "顯示設定", "ディスプレイ設定", "Anzeigeeinstellungen",
    ]),
    command(Background, "personalize", "palette", "Personalize", "个性化", &["個人化", "個人設定", "Anpassen"]),
    command(Background, "showdesktopicons", "desktop", "Show desktop icons", "显示桌面图标", &[
        "顯示桌面圖示", "デスクトップ アイコンの表示",
    ]),
    command(Background, "autoarrangeicons", "group", "Auto arrange icons", "自动排列图标", &["自動排列圖示", "アイコンの自動整列"]),
    command(Background, "aligniconstogrid", "group", "Align icons to grid", "将图标与网格对齐", &[
        "將圖示對齊格線", "アイコンを等間隔に整列",
    ]),
    command(Background, "showmoreoptions", "ellipsis", "Show more options", "显示更多选项", &[
        "顯示其他選項", "その他のオプションを確認",
    ]),

    command(Drive, "mapnetworkdrive", "network", "Map network drive", "映射网络驱动器", &[
        "連線網路磁碟機", "ネットワーク ドライブの割り当て",
    ]),
    command(Drive, "disconnectnetworkdrive", "network", "Disconnect network drive", "断开网络驱动器的连接", &[
        "中斷網路磁碟機", "ネットワーク ドライブの切断",
    ]),
    command(Drive, "format", "drive", "Format", "格式化", &["フォーマット"]),
    command(Drive, "eject", "eject", "Eject", "弹出", &["取り出し", "Auswerfen"]),
    command(Drive, "mount", "drive", "Mount", "装载", &["掛接", "マウント"]),
    command(Drive, "burnimage", "drive", "Burn disc image", "刻录光盘映像", &["燒錄光碟映像"]),
    command(Drive, "turnonbitlocker", "shield", "Turn on BitLocker", "启用 BitLocker", &["開啟 BitLocker"]),
    command(Drive, "managebitlocker", "shield", "Manage BitLocker", "管理 BitLocker", &[]),
    command(Drive, "unlockdrive", "shield", "Unlock Drive", "解锁驱动器", &["解除磁碟機鎖定"]),
    command(Drive, "changebitlockerpassword", "shield", "Change BitLocker password", "更改 BitLocker 密码", &["變更 BitLocker 密碼"]),
    command(Drive, "openautoplay", "drive", "Open AutoPlay", "打开自动播放", &["打开“自动播放”", "開啟自動播放"]),

    command(Virtual, "manage", "settings", "Manage", "管理", &["Verwalten", "Gérer", "Administrar"]),
    command(Virtual, "addnetworklocation", "network", "Add a network location", "添加一个网络位置", &[
        "添加网络位置", "新增網路位置",
    ]),
    command(Virtual, "emptyrecyclebin", "trash", "Empty Recycle Bin", "清空回收站", &[
        "清空資源回收筒", "清理資源回收筒", "ごみ箱を空にする", "Papierkorb leeren", "Vider la corbeille", "Vaciar la papelera de reciclaje",
    ]),
    command(Virtual, "undelete", "undo", "Restore", "还原", &["還原", "Wiederherstellen", "Restaurer"]),
    command(Virtual, "restoreall", "undo", "Restore all items", "还原所有项目", &["還原所有項目", "すべての項目を元に戻す"]),
    command(Virtual, "restoreselected", "undo", "Restore the selected items", "还原选定的项目", &["還原選取的項目"]),
    command(Virtual, "recyclebinproperties", "info", "Recycle Bin properties", "回收站属性", &["資源回收筒內容"]),
    command(Virtual, "systemproperties", "info", "System properties", "系统属性", &["系統內容"]),
    command(Virtual, "opencontrolpanel", "settings", "Open Control Panel", "打开控制面板", &["开启控制面板", "開啟控制台"]),
    command(Virtual, "opensettings", "settings", "Open Settings", "打开设置", &["打开“设置”", "開啟設定"]),
    command(Virtual, "showondesktop", "desktop", "Show on desktop", "在桌面上显示", &["顯示於桌面"]),
    command(Virtual, "restoredefaultlibraries", "refresh", "Restore default libraries", "还原默认库", &["還原預設媒體櫃"]),
    command(Virtual, "emptyrecent", "trash", "Clear recent items list", "清除最近使用的项目列表", &["清除最近使用的項目清單"]),
];

#[rustfmt::skip]
static CHILD_COMMANDS: &[(&str, NativeCommand)] = &[
    ("new", command(File, "new.folder", "folder-plus", "Folder", "文件夹", &["資料夾", "フォルダー"])),
    ("new", command(File, "new.shortcut", "link", "Shortcut", "快捷方式", &["捷徑", "ショートカット"])),
    ("new", command(File, "new.text", "edit", "Text Document", "文本文档", &["文字文件", "テキスト ドキュメント"])),
    ("new", command(File, "new.zip", "archive", "Compressed (zipped) Folder", "压缩(zipped)文件夹", &["压缩(zipped) 文件夹", "壓縮的 (zipped) 資料夾"])),
    ("sendto", command(File, "sendto.zip", "archive", "Compressed (zipped) Folder", "压缩(zipped)文件夹", &["压缩(zipped) 文件夹", "壓縮的 (zipped) 資料夾"])),
    ("sendto", command(File, "sendto.desktop", "desktop", "Desktop (create shortcut)", "桌面快捷方式", &["桌面 (建立捷徑)"])),
    ("sendto", command(File, "sendto.mail", "link", "Mail recipient", "邮件接收者", &["郵件收件者"])),
    ("eye", command(Background, "view.extra_large", "eye", "Extra large icons", "超大图标", &["特大圖示"])),
    ("eye", command(Background, "view.large", "eye", "Large icons", "大图标", &["大圖示"])),
    ("eye", command(Background, "view.medium", "eye", "Medium icons", "中等图标", &["中圖示"])),
    ("eye", command(Background, "view.small", "eye", "Small icons", "小图标", &["小圖示"])),
    ("eye", command(Background, "view.details", "eye", "Details", "详细信息", &["詳細資料"])),
    ("eye", command(Background, "view.list", "eye", "List", "列表", &["清單"])),
    ("eye", command(Background, "view.tiles", "eye", "Tiles", "平铺", &["並排"])),
    ("eye", command(Background, "view.content", "eye", "Content", "内容", &[])),
    ("sortby", command(Background, "sort.name", "sort", "Name", "名称", &["名稱"])),
    ("sortby", command(Background, "sort.modified", "sort", "Date modified", "修改日期", &[])),
    ("sortby", command(Background, "sort.type", "sort", "Type", "类型", &["類型"])),
    ("sortby", command(Background, "sort.size", "sort", "Size", "大小", &[])),
    ("sortby", command(Background, "sort.asc", "sort", "Ascending", "递增", &["升序", "遞增"])),
    ("sortby", command(Background, "sort.desc", "sort", "Descending", "递减", &["降序", "遞減"])),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::{NativeMenuItem, infer_verb, native_display_title};
    use std::collections::HashSet;

    #[test]
    fn scoped_commands_round_trip_only_below_their_parent() {
        for (parent, command) in CHILD_COMMANDS {
            assert!(native_command(parent).is_some());
            assert_eq!(native_command(command.verb), Some(command));
            for label in command.labels() {
                assert_eq!(native_child_command(parent, label), Some(command));
                assert_eq!(native_child_command("vendor", label), None);
                assert_eq!(infer_verb(label), None);
            }
        }
    }

    #[test]
    fn every_verb_and_localized_caption_round_trips_without_collisions() {
        let mut verbs = HashSet::new();
        for command in NATIVE_COMMANDS {
            assert!(!command.verb.is_empty() && !command.icon.is_empty());
            assert!(verbs.insert(command.verb.to_ascii_lowercase()));
            assert_eq!(native_command(&command.verb.to_uppercase()), Some(command));
            for locale in [UiLocale::EnUs, UiLocale::ZhCn] {
                assert!(!command.category.label(locale).is_empty());
                assert_eq!(
                    native_command_by_title(command.label(locale)),
                    Some(command)
                );
            }
            for title in command.labels() {
                assert!(!native_title_key(title).is_empty());
                assert_eq!(infer_verb(title), Some(command.verb), "{title}");
            }
        }
    }

    #[test]
    fn virtual_and_desktop_commands_keep_distinct_rule_keys() {
        for (raw, verb) in [
            ("&Restore", "undelete"),
            ("还原(&E)", "undelete"),
            ("还原以前的版本(&V)", "restore"),
            ("清空回收站(&B)…", "emptyrecyclebin"),
            ("&Restore all items", "restoreall"),
            ("管理（&G）", "manage"),
            ("显示设置(&D)", "displaysettings"),
            ("&Personalize", "personalize"),
            ("全部解压缩(&T)...", "extractall"),
            ("粘贴快捷方式(&S)", "pastelink"),
            ("在此处打开 PowerShell 窗口(&S)", "powershell"),
            ("用记事本编辑", "editinnotepad"),
            ("&View", "eye"),
        ] {
            assert_eq!(infer_verb(&native_display_title(raw)), Some(verb), "{raw}");
        }
        assert_eq!(
            native_command("RESTORE").unwrap().label(UiLocale::EnUs),
            "Restore previous versions"
        );
    }

    #[test]
    fn unknown_verbs_shortcuts_and_partial_matches_do_not_select_commands() {
        let item = NativeMenuItem {
            raw_title: "&Restore".into(),
            verb: Some("vendor.restore".into()),
            ..NativeMenuItem::default()
        };
        assert_eq!(item.effective_verb(), Some("vendor.restore"));
        assert!(native_command(item.effective_verb().unwrap()).is_none());
        assert!(!item.is_command());
        for title in [
            "",
            "123",
            "Other\tRestore",
            "Restore from backup",
            "清空回收站并退出",
            "Edit with Notepad++",
            "Name",
            "Folder",
        ] {
            assert_eq!(infer_verb(title), None, "{title}");
        }
    }
}
