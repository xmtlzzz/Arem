use std::sync::Arc;

use arem_core::{BuiltinCommand, UiLocale};

macro_rules! translations {
    ($($key:ident => ($zh:literal, $en:literal)),+ $(,)?) => {
        #[derive(Clone, Copy, Debug)]
        pub enum RuntimeText { $($key),+ }

        impl RuntimeText {
            pub const ALL: &[Self] = &[$(Self::$key),+];

            pub fn get(self, locale: UiLocale) -> &'static str {
                let (zh, en) = match self { $(Self::$key => ($zh, $en)),+ };
                match locale {
                    UiLocale::ZhCn => zh,
                    UiLocale::EnUs => en,
                }
            }
        }
    };
}

translations! {
    // Studio shell and preview
    ItemsTab => ("自定义菜单", "Custom Menu"),
    ItemsDescription => ("组织菜单项、子菜单和执行命令。", "Organize menu items, submenus, and commands."),
    NativeTab => ("原生菜单规则", "Native Menu Rules"),
    ApplicationsTab => ("右键应用管理", "Menu apps"),
    ApplicationsDescription => ("开关仅控制 Arem 的原生菜单，保存配置后生效。不会停用 Windows 扩展或更改自定义命令。", "Switches affect native rows in Arem after saving. Windows extensions and custom commands stay unchanged."),
    InspectorTab => ("菜单检查器", "Menu Inspector"),
    SnapshotPreview => ("真实菜单 · 草稿预览 · 不执行命令", "Captured menu · Draft preview only"),
    CaptureNext => ("读取下一次右键", "Capture next menu"),
    ClearCapture => ("清除快照", "Clear snapshot"),
    CancelCapture => ("取消读取", "Cancel capture"),
    InspectFilter => ("筛选标题或命令", "Filter by title or command"),
    Searching => ("正在搜索子菜单…", "Searching submenus…"),
    InspectorHelp => ("启用 Arem 后，在资源管理器中右键文件或空白处。展开需要的子菜单，再按 Esc 关闭。文件路径、菜单标题和图标仅保留在当前窗口，创建规则并保存后会写入匹配条件。", "With Arem enabled, right-click in Explorer. Open the submenus you want to inspect, then dismiss the menu. Paths, labels and icons stay in this window. Only rule settings are saved."),
    CaptureWaiting => ("等待下一次资源管理器右键，60 秒内有效。", "Waiting up to 60 seconds for the next Explorer menu."),
    InspectAmbiguous => ("此标题或父菜单无法唯一识别，请在原生菜单规则中手动设置。", "The item or a parent is ambiguous. Use Native Menu Rules to refine the match."),
    InspectDrag => ("左侧是原始顺序。拖到同层同分区的命令上，可将它移到该项前面。右侧预览草稿效果。", "Drag an original entry onto a sibling in the same section to place it before that entry. The preview shows the draft order."),
    InspectUnloaded => ("未展开", "Not loaded"),
    InspectDisabled => ("原生禁用", "Native disabled"),
    InspectNoMatch => ("没有匹配的命令", "No matching commands"),
    InspectOriginal => ("原始菜单", "Original menu"),
    InspectRule => ("命中规则", "Matched rules"),
    InspectTitle => ("按原始标题匹配", "Match by original title"),
    InspectorDescription => ("读取一次真实右键菜单，选中命令来编辑规则。", "Capture a single Explorer menu and select commands to create rules."),
    InspectorCaptureFailed => ("无法读取常驻运行时的菜单快照", "Could not capture the resident runtime menu"),
    CompactQuick => ("精简菜单，收起快捷栏中已有的可用命令", "Hide duplicates of available quick actions"),
    PlaceBefore => ("移到指定项前", "Place before"),
    PlaceAfter => ("移到指定项后", "Place after"),
    AnchorTitle => ("同级目标的原始标题", "Original title of the target sibling"),
    SeparatorBefore => ("前方", "Before"),
    SeparatorAfter => ("后方", "After"),
    SeparatorBoth => ("前后", "Both"),
    ShiftRule => ("仅按住 Shift 时应用规则", "Apply rule only when Shift is held"),
    ToggleDesktop => ("显示或还原桌面", "Toggle desktop"),
    MinimizeAll => ("最小化所有窗口", "Minimize all windows"),
    UndoMinimizeAll => ("撤销全部最小化", "Undo minimize all"),
    CascadeWindows => ("层叠窗口", "Cascade windows"),
    ShowWindowsStacked => ("堆叠显示窗口", "Show windows stacked"),
    ShowWindowsSideBySide => ("并排显示窗口", "Show windows side by side"),
    NativeDescription => ("调整快捷操作和资源管理器自带的菜单项。", "Customize quick actions and Explorer menu entries."),
    ThemeTab => ("外观与主题", "Appearance"),
    ThemeDescription => ("调整菜单材质、色彩、尺寸和搜索行为。", "Tune the menu material, colors, dimensions, and search."),
    SystemTab => ("系统集成", "System Integration"),
    Taskbar => ("任务栏", "Taskbar"),
    TaskbarBlank => ("任务栏空白处", "Empty taskbar space"),
    TaskbarOff => ("关闭", "Off"),
    RightClick => ("右键", "Right-click"),
    CtrlRightClick => ("Ctrl + 右键", "Ctrl + right-click"),
    TaskbarHint => ("鼠标在任务栏空白处短暂停留后右键。按住 Ctrl + Shift 可使用原菜单。按钮和托盘不接管。", "Pause over empty taskbar space before right-clicking. Hold Ctrl + Shift for the original menu. Buttons and tray icons are excluded."),
    TaskbarRules => ("在自定义菜单中把顶层项目设为「任务栏」，即可添加命令。保存后生效，无需重启资源管理器。", "Set a top-level custom item’s target to Taskbar to add commands. Save to apply without restarting Explorer."),
    SystemDescription => ("管理当前用户的资源管理器集成与配置文件。", "Manage Explorer integration and settings for the current user."),
    EnableArem => ("启用 Arem", "Enable Arem"),
    Unsaved => ("未保存", "Unsaved"),
    PopOut => ("弹出测试菜单", "Test Popup"),
    SaveConfig => ("保存配置", "Save Settings"),
    SwitchLanguage => ("切换到 English", "Switch to 中文"),
    ExplorerHook => ("资源管理器 Hook", "Explorer Hook"),
    Checking => ("检测中", "Checking"),
    PendingRegistration => ("待注册", "Registration pending"),
    Registered => ("已注册", "Registered"),
    Listening => ("监听中", "Listening"),
    Offline => ("离线", "Offline"),
    LivePreview => ("实时预览", "Live Preview"),
    PreviewSearch => ("搜索菜单 (Ctrl+F)", "Search menu (Ctrl+F)"),
    PreviewHint => ("点击菜单项查看执行内容。", "Click a menu item to see what it does."),
    PreviewHistory => ("交互记录", "Activity"),
    ExecutePreview => ("在预览中真实执行自定义命令", "Run custom commands in preview"),
    File => ("文件", "File"),
    Folder => ("文件夹", "Folder"),
    Background => ("空白处", "Background"),
    Multiple => ("多选", "Multiple"),
    ShiftFile => ("Shift+文件", "Shift+File"),
    VirtualFolder => ("虚拟目录", "Virtual folder"),
    VirtualPreview => ("回收站 · 虚拟目录空白处", "Recycle Bin · virtual background"),
    AddArchive => ("添加到压缩包…", "Add to archive…"),
    ExtractHere => ("解压到此处", "Extract here"),
    GiveAccess => ("授予访问权限", "Give access to"),
    RestoreVersions => ("还原以前的版本", "Restore previous versions"),
    MenuDismissed => ("菜单已关闭", "Menu dismissed"),
    NoSelectedPaths => ("没有匹配的选中路径", "No matching selected paths"),
    PreviewExecuted => ("已执行", "Executed"),
    PreviewFailed => ("执行失败", "Execution failed"),
    SearchMenu => ("搜索菜单…", "Search menu…"),
    NoSearchMatches => ("没有匹配的菜单项", "No matching menu items"),
    EmptyMenu => ("当前没有可显示的菜单项", "No menu items to show"),
    ParentMenu => ("上级菜单", "Parent Menu"),
    Unavailable => ("当前不可用", "Unavailable"),
    Native => ("原生", "Native"),
    Custom => ("自定义", "Custom"),

    // Custom menu builder
    MenuScene => ("菜单场景", "Menu scene"),
    QuickTemplates => ("快速添加模板", "Quick Templates"),
    QuickCreate => ("快速新建", "Quick Create"),
    CopyTools => ("复制工具", "Copy tools"),
    Places => ("常用位置", "Go to"),
    FolderMenu => ("动态目录", "Folder menu"),
    FolderMenuRoot => ("本地目录", "Local folder"),
    FolderMenuHint => ("选择本地固定磁盘上的文件夹。后台最多展开三级，每层每个目录最多 32 项。跳过隐藏目录、系统目录和链接。", "Choose a folder on a fixed local drive. Browse up to three levels with up to 32 children per folder. Hidden, system and linked folders are skipped."),
    FolderMenuRefresh => ("刷新目录预览", "Refresh folder preview"),
    ParentTip => ("上一级目录", "Parent folder"),
    DirsTip => ("去重后的所在目录，每行一项", "Distinct containing folders, one per line"),
    ExtsTip => ("扩展名，每行一项", "Extensions, one per line"),
    UriTip => ("首个选中项的文件 URI", "File URI for the first item"),
    UrisTip => ("文件 URI，每行一项", "File URIs, one per line"),
    MarkdownTip => ("Markdown 链接，每行一项", "Markdown links, one per line"),
    CreateFile => ("新建文件", "Create File"),
    CreateFolder => ("新建文件夹", "Create Folder"),
    CreateName => ("名称模板", "Name pattern"),
    CreateContent => ("初始内容（UTF-8 原文）", "Initial content (literal UTF-8)"),
    CreateHelp => ("仅在文件夹或桌面空白处可用。名称支持 {date}、{time}、{guid}。重名自动编号，预览不会写入磁盘。", "Available on folder and desktop backgrounds. Use {date}, {time} or {guid}. Existing names get a number. Preview never writes to disk."),
    CreateSample => ("名称示例", "Example name"),
    CreatePreview => ("仅预览", "Preview only"),
    OpenWithApp => ("用软件打开", "Open with App"),
    TerminalHere => ("在此打开终端", "Open Terminal Here"),
    RunScript => ("运行脚本", "Run Script"),
    CopyPath => ("复制路径", "Copy Path"),
    JumpToFolder => ("快捷跳转目录", "Jump to Folder"),
    WebSearch => ("网页搜索", "Web Search"),
    Submenu => ("子菜单", "Submenu"),
    Separator => ("分隔线", "Separator"),
    Item => ("菜单项", "Menu item"),
    MenuStructure => ("菜单结构", "Menu Structure"),
    UpOneLevel => ("返回上一级", "Back to parent"),
    AddItem => ("添加菜单项", "Add Item"),
    Duplicate => ("复制", "Duplicate"),
    Copy => ("复制", "Copy"),
    CopySuffix => ("副本", "copy"),
    Delete => ("删除", "Delete"),
    Untitled => ("未命名", "Untitled"),
    EnableItem => ("启用菜单项", "Enable menu item"),
    MoveUp => ("上移", "Move up"),
    MoveDown => ("下移", "Move down"),
    RemoveChild => ("移除子项", "Remove child"),
    EmptyLevel => ("此级菜单还没有项目。", "This menu level has no items yet."),
    NewItem => ("新菜单项", "New Menu Item"),
    NewSubmenu => ("新子菜单", "New Submenu"),
    BasicInfo => ("基本信息", "Basic Information"),
    ItemName => ("名称", "Name"),
    Icon => ("图标", "Icon"),
    AutoIcon => ("自动 (软件图标)", "Auto (App Icon)"),
    DefaultIcon => ("默认", "Default"),
    IconKey => ("自定义图标键", "Custom icon key"),
    OptionalIconKey => ("图标键（可选）", "Icon key (optional)"),
    IconKeyExample => ("例如 terminal、folder 或 @sel.ext", "For example, terminal, folder, or @sel.ext"),
    TerminalIcon => ("终端", "Terminal"),
    CodeIcon => ("代码", "Code"),
    TrashIcon => ("回收站", "Trash"),
    ShieldIcon => ("盾牌", "Shield"),
    SettingsIcon => ("设置", "Settings"),
    LinkIcon => ("链接", "Link"),
    SearchIcon => ("搜索", "Search"),
    WrenchIcon => ("扳手", "Wrench"),
    GlobeIcon => ("地球", "Globe"),
    GitIcon => ("Git 分支", "Git branch"),
    ArchiveIcon => ("压缩包", "Archive"),
    StarIcon => ("星标", "Star"),
    InfoIcon => ("信息", "Information"),
    PlayIcon => ("播放", "Play"),
    EditIcon => ("编辑", "Edit"),
    AppliesTo => ("适用场景", "Applies to"),
    AllTargets => ("全部", "All"),
    OnlyFiles => ("仅文件", "Files only"),
    OnlyFolders => ("仅文件夹", "Folders only"),
    Action => ("执行动作", "Action"),
    ChooseAction => ("选择此菜单项要执行的动作。", "Choose an action for this item."),
    Launch => ("启动程序", "Launch Program"),
    ShellCommand => ("Shell 命令", "Shell Command"),
    CopyToClipboard => ("复制文本", "Copy Text"),
    OpenUrl => ("打开网址", "Open URL"),
    BuiltinCommand => ("内置命令", "Built-in Command"),
    Program => ("程序", "Program"),
    EmptyProgram => ("请选择或输入程序。", "Choose or enter a program."),
    ProgramExample => ("例如 wt.exe", "For example, wt.exe"),
    BrowseProgram => ("浏览程序…", "Browse…"),
    ChooseProgram => ("选择 .exe 可执行程序", "Select an .exe program"),
    BrowseProgramFailed => ("无法浏览程序", "Could not browse for a program"),
    WorkingDirectory => ("工作目录", "Working directory"),
    WorkingDirectoryExample => ("例如 @sel.dir", "For example, @sel.dir"),
    BrowseFolder => ("选择文件夹…", "Browse…"),
    BrowseDestination => ("选择目录…", "Choose Folder…"),
    ChooseFolder => ("选择文件夹", "Select a folder"),
    BrowseFolderFailed => ("无法浏览文件夹", "Could not browse for a folder"),
    Arguments => ("参数", "Arguments"),
    ArgumentsExample => ("例如 -d \"@sel.dir\"", "For example, -d \"@sel.dir\""),
    SelectedPathTip => ("当前选中文件的路径", "Path of the selected item"),
    SelectedDirTip => ("所在目录", "Containing directory"),
    SelectedNameTip => ("选中项的文件名", "Name of the selected item"),
    SelectedExtTip => ("选中项的扩展名", "Extension of the selected item"),
    SelectedPosixTip => ("使用正斜杠的选中路径", "Selected path with forward slashes"),
    SelectedPathsTip => ("所有选中路径，各自作为独立参数", "All selected paths as separate arguments"),
    PathLines => ("完整路径，每行一项", "Full paths, one per line"),
    NameLines => ("文件名，每行一项", "Names, one per line"),
    StemLines => ("文件名去掉最后一个扩展名，每行一项", "Names without the last extension, one per line"),
    PosixLines => ("正斜杠路径，每行一项", "Forward-slash paths, one per line"),
    Administrator => ("管理员权限", "Run as administrator"),
    Shell => ("命令环境", "Shell"),
    Script => ("命令脚本", "Script"),
    ScriptPlaceholder => ("在此输入命令", "Enter a command"),
    KeepOpen => ("保持窗口开启", "Keep window open"),
    ClipboardTemplate => ("文本模板", "Text template"),
    ClipboardTemplateExample => ("例如 @sel.posix", "For example, @sel.posix"),
    Url => ("网址", "URL"),
    Position => ("位置", "Position"),
    Top => ("顶部", "Top"),
    Middle => ("中部", "Middle"),
    Bottom => ("底部", "Bottom"),
    Subtitle => ("副标题", "Subtitle"),
    SubtitleExample => ("可选，例如 @sel.ext", "Optional, for example @sel.ext"),
    TargetTypes => ("目标类型", "Target types"),
    AnyTarget => ("任意", "Any"),
    Desktop => ("桌面", "Desktop"),
    Drive => ("驱动器", "Drive"),
    SelectionCount => ("选择数量", "Selection count"),
    AnySelection => ("不限", "Any"),
    SingleSelection => ("单项", "Single"),
    MultipleSelection => ("多项", "Multiple"),
    SameExtension => ("同扩展名多选", "Same extension (multiple)"),
    Extensions => ("扩展名", "Extensions"),
    ShiftOnly => ("仅按住 Shift 时显示", "Show only when Shift is held"),
    WhereExpression => ("where 表达式", "where expression"),
    WhereMatches => ("条件匹配当前预览", "Conditions match preview"),
    WhereDoesNotMatch => ("条件不匹配当前预览", "Conditions do not match preview"),
    WhereInvalid => ("语法错误", "Syntax error"),
    WhereUnrestricted => ("未限制 where 条件", "No where condition"),
    HiddenWindow => ("隐藏窗口", "Hide window"),
    ForEach => ("逐个选中项执行", "Run for each selected item"),
    SubmenuContents => ("子菜单内容", "Submenu Contents"),
    AddChild => ("添加子项", "Add Child Item"),
    AddChildSubmenu => ("添加下级子菜单", "Add Child Submenu"),
    AddChildSeparator => ("添加子分隔线", "Add Child Separator"),

    // Native rules
    QuickActions => ("快捷操作栏", "Quick Actions"),
    ShowQuickActions => ("显示快捷操作栏", "Show quick actions"),
    RestoreQuickActions => ("添加默认快捷操作", "Restore default quick actions"),
    UnconfiguredRule => ("待设置匹配条件", "No match configured"),
    EnableRule => ("启用原生规则", "Enable native rule"),
    AddRuleHint => ("添加一条规则以筛选原生菜单项。", "Add a rule to filter native menu items."),
    NativeMenus => ("资源管理器与第三方菜单", "Explorer and Third-Party Menus"),
    ShowNativeItems => ("显示原生菜单项", "Show native menu items"),
    AddRule => ("添加规则", "Add Rule"),
    DeleteRule => ("删除规则", "Delete Rule"),
    RulePresets => ("常用规则", "Rule Presets"),
    HideSharingPreset => ("隐藏「授予访问权限」", "Hide ‘Give access to’"),
    HideVersionsPreset => ("隐藏「还原以前的版本」", "Hide ‘Restore previous versions’"),
    GroupToolsPreset => ("将 7-Zip / Git 收纳到「工具」", "Group 7-Zip and Git in ‘Tools’"),
    Hide => ("隐藏", "Hide"),
    Rename => ("重命名", "Rename"),
    MoveToSubmenu => ("移到子菜单", "Move to submenu"),
    PinTop => ("置顶", "Pin to top"),
    PinBottom => ("置底", "Pin to bottom"),
    Tools => ("工具", "Tools"),
    RuleDetails => ("规则属性", "Rule Details"),
    MatchTitle => ("匹配标题", "Match title"),
    MatchTitleExample => ("例如 Properties", "For example, Properties"),
    Verb => ("Verb（可选）", "Verb (optional)"),
    VerbExample => ("例如 properties", "For example, properties"),
    Operation => ("操作", "Operation"),
    NewTitle => ("新标题", "New title"),
    SubmenuTitle => ("子菜单标题", "Submenu title"),

    // Theme controls
    ThemePresets => ("主题预设", "Theme Presets"),
    DarkFluent => ("深色 Fluent", "Dark Fluent"),
    LightFluent => ("浅色 Fluent", "Light Fluent"),
    NilesoftDark => ("深色 Nilesoft", "Nilesoft Dark"),
    MidnightGlass => ("午夜玻璃", "Midnight Glass"),
    MaterialAndSize => ("材质与尺寸", "Material and Size"),
    WindowBackground => ("窗口背景", "Window background"),
    Acrylic => ("亚克力", "Acrylic"),
    Mica => ("云母", "Mica"),
    Transparent => ("透明", "Transparent"),
    Solid => ("纯色", "Solid"),
    Opacity => ("不透明度", "Opacity"),
    CornerRadius => ("圆角半径", "Corner radius"),
    MenuMinWidth => ("菜单最小宽度", "Minimum menu width"),
    MenuMaxWidth => ("菜单最大宽度", "Maximum menu width"),
    RowHeight => ("菜单行高", "Row height"),
    FontSize => ("字号", "Font size"),
    Typography => ("字体与字号", "Typography & Font Size"),
    TypographyDesc => ("调整右键菜单文字大小，可跟随 Windows 原生菜单字号。", "Adjust menu typography, or follow Windows' native menu font size."),
    FollowSystemFontSize => ("跟随 Windows 原生菜单字号", "Follow Windows native menu font size"),
    FollowSystem => ("跟随系统", "System"),
    Shadow => ("显示阴影", "Show shadow"),
    MenuColors => ("菜单色彩", "Menu Colors"),
    SurfaceColor => ("菜单底色", "Menu background"),
    AccentColor => ("强调色", "Accent color"),
    ForegroundColor => ("文字颜色", "Text color"),
    BorderColor => ("边框颜色", "Border color"),
    MutedColor => ("次要文字", "Secondary text"),
    HoverColor => ("悬停背景", "Hover background"),
    IceBlue => ("冰蓝", "Ice blue"),
    Cornflower => ("矢车菊蓝", "Cornflower"),
    Violet => ("紫罗兰", "Violet"),
    Mint => ("薄荷绿", "Mint"),
    Amber => ("琥珀", "Amber"),
    Rose => ("玫瑰粉", "Rose"),
    HexColorHint => ("请输入 6 位或 8 位十六进制颜色。", "Enter a 6- or 8-digit hex color."),
    MenuBehavior => ("菜单交互", "Menu Behavior"),
    TypeToSearch => ("启用键入搜索", "Enable type-to-search"),

    // System settings and feedback
    NamedPipe => ("命名管道 IPC", "Named pipe IPC"),
    SystemTray => ("系统托盘", "System tray"),
    Running => ("运行中", "Running"),
    RemoteTimingsLoading => ("正在读取常驻运行时统计…", "Reading resident runtime timings…"),
    RemoteTimingsUnavailable => ("常驻运行时离线，无法读取响应统计。", "Resident runtime is offline; timings are unavailable."),
    Found => ("已找到", "Found"),
    Missing => ("未找到", "Missing"),
    ComRegistration => ("COM 注册", "COM registration"),
    Unregistered => ("未注册", "Unregistered"),
    MissingFile => ("文件缺失", "File missing"),
    MissingHookDll => ("在 arem-app.exe 同目录未找到 arem_hook.dll。", "arem_hook.dll was not found beside arem-app.exe."),
    IncompleteRegistration => ("未完整注册", "Registration incomplete"),
    ComMismatch => ("版本不匹配", "Version mismatch"),
    SwitchToCurrentVersion => ("切换到当前版本", "Switch to this version"),
    SwitchDllReminder => ("已注册当前目录的 DLL。请重启资源管理器以换载新版并释放旧 DLL 占用。", "Registered the current DLL. Restart Explorer to load it and release the old DLL."),
    ClassicMenu => ("Windows 11 经典菜单", "Windows 11 classic menu"),
    ExternalClassic => ("已启用，Arem 无还原记录", "Enabled without an Arem backup"),
    ChangedClassic => ("设置已被其他程序更改，将保留现状", "Changed outside Arem. Current setting will be kept."),
    UnknownClassic => ("无法核实设置或还原记录", "Cannot verify the setting or backup"),
    ReleaseClassic => ("清除失效的还原记录", "Discard Stale Backup"),
    Enabled => ("已启用", "Enabled"),
    DefaultMode => ("默认模式", "Default mode"),
    ExplorerIntegration => ("资源管理器集成", "Explorer Integration"),
    RegistrationHint => ("仅影响当前用户。注销 Hook 时，Arem 只还原由它启用且此后未被更改的经典菜单设置。原先已启用或没有还原记录的设置会保留。", "Applies to the current user. Unregistering the hook restores the previous menu only if Arem enabled classic mode and the value still matches. Existing settings without an Arem backup are kept."),
    HookUpdateHint => ("更新或重新构建 arem_hook.dll 后，点击「重启资源管理器」加载新版 DLL。", "After updating or rebuilding arem_hook.dll, click Restart Explorer to load the new DLL."),
    MenuRenderer => ("菜单渲染器", "Menu renderer"),
    MenuRendererDesc => ("新配置默认用 Win32 原生。试用仅覆盖单个本地 TXT 或文件夹。Win32 原生支持本地文件与文件夹、虚拟目录、UNC 路径、透明/Acrylic/Mica 主题、不透明度与本地图标包；仅读屏环境（以及试用档的非本地场景）会回退 GPUI。", "New configurations use Win32 native. Trial covers one local TXT file or folder. Win32 native supports local files and folders, virtual folders, UNC paths, transparent/Acrylic/Mica themes, opacity and local icon packs; only screen readers (and non-local scenes in trial mode) fall back to GPUI."),
    RendererGpui => ("GPUI 兼容", "GPUI compatibility"),
    RendererWin32Trial => ("Win32 试用", "Win32 trial"),
    RendererWin32Native => ("Win32 原生", "Win32 native"),
    EnableClassic => ("启用经典菜单", "Enable Classic Menu"),
    RestoreWindowsMenu => ("还原原有菜单设置", "Restore Previous Menu Setting"),
    RegisterHook => ("注册 Hook", "Register Hook"),
    EnableVirtualFolders => ("启用虚拟文件夹", "Enable virtual folders"),
    DisableVirtualFolders => ("停用虚拟文件夹", "Disable virtual folders"),
    VirtualFolderHint => ("这会为当前用户注册 Windows Folder 菜单处理程序，覆盖普通目录和部分虚拟文件夹。可单独停用，注销 Hook 时也会移除。", "Register the Windows Folder menu handler for this user. It covers ordinary folders and some virtual folders. Disable it here or unregister the hook to remove it."),
    UnregisterHook => ("注销并清理 Hook", "Unregister Hook"),
    UnregisterAndRestartExplorer => ("一键注销并重启资源管理器（推荐，立即释放 DLL 占用）", "Unregister & Restart Explorer (Recommended, unlocks DLL)"),
    UnregisterRegistryOnly => ("仅注销注册表", "Unregister Registry Only"),
    UnregisterCleanupHint => ("一键清理会注销 Hook、移除 Arem 登录启动项、重启资源管理器，并检查旧 DLL 是否仍被占用。", "One-click cleanup unregisters the hook, removes Arem startup, restarts Explorer, and checks whether the old DLL is still locked."),
    UnregisterRegistryOnlyHint => ("仅注销注册表不会释放 Explorer 已加载的 DLL；之后必须重启资源管理器才能删除或移动 arem_hook.dll。", "Registry-only unregistration does not unload the DLL from Explorer; restart Explorer before deleting or moving arem_hook.dll."),
    UnregisterRegistryOnlyDone => ("已仅从注册表注销 Hook。请先重启资源管理器，再删除或移动 arem_hook.dll。", "Unregistered the hook from the registry only. Restart Explorer before deleting or moving arem_hook.dll."),
    RestartExplorer => ("重启资源管理器", "Restart Explorer"),
    RefreshStatus => ("刷新状态", "Refresh Status"),
    RestartHint => ("资源管理器窗口将关闭并重新启动。", "Explorer windows will close and restart."),
    BypassKey => ("额外绕过键", "Additional Bypass Key"),
    NoKey => ("无", "None"),
    BypassHint => ("按住 Win 或 Ctrl+Shift 再右键，始终可以绕过 Arem。这里选择的是额外绕过键，选「无」仍保留这两组快捷键。其他菜单扩展可能仍会生效。", "Hold Win or Ctrl+Shift while right-clicking to bypass Arem. Both shortcuts always work, even if you select None for the additional key. Other menu extensions may still apply."),
    StartupTitle => ("登录 Windows 时自动启动", "Start on Windows sign-in"),
    StartupEnabled => ("已开启", "On"),
    StartupDisabled => ("未开启", "Off"),
    StartupLegacy => ("旧版入口", "Legacy entry"),
    StartupOther => ("指向其他目录", "Different folder"),
    StartupExternal => ("外部程序占用", "External program"),
    StartupMigrate => ("启用当前版本", "Enable current version"),
    StartupHint => ("使用当前目录的 arem-runtime.exe --runtime（缺少时回退 arem-app.exe）写入 HKCU 登录启动项；外部程序占用的值不会被覆盖或删除。", "Writes an HKCU sign-in entry for arem-runtime.exe --runtime in this folder (falling back to arem-app.exe). External values are never overwritten or deleted."),
    ConfigFile => ("配置文件", "Configuration File"),
    ConfigHistory => ("配置版本管理", "Configuration history"),
    UndoDraft => ("撤销", "Undo"),
    RedoDraft => ("重做", "Redo"),
    RestoreConfig => ("恢复上个可用版本到草稿", "Restore previous working draft"),
    ExportBundle => ("导出完整配置", "Export configuration bundle"),
    BackupFailed => ("配置已保存，更新恢复副本失败", "Saved, but recovery copy failed"),
    NoChanges => ("草稿与已应用配置相同。", "The draft matches the applied settings."),
    HistoryHint => ("撤销和恢复仅修改草稿，保存后生效。导出目录 exports 包含草稿、主题和引用的模块，分享前请检查路径及命令。", "Undo and restore change the draft until you save. Bundles in exports include the draft, theme and referenced modules. Check paths and commands before sharing."),
    FixConfigBeforeSave => ("请修复配置文件或模块后重新加载，避免覆盖原有配置。", "Fix the configuration or module and reload before saving to avoid overwriting the original."),
    Modules => ("菜单模块", "Menu modules"),
    ModuleHint => ("在配置目录下创建 imports 文件夹，放入可信的 TOML 文件。按列表顺序追加规则，保存后生效。外部编辑后请刷新。", "Create an imports folder in the configuration directory for trusted TOML files. Rules are appended in list order. Refresh after external edits and save to apply."),
    ModuleFile => ("模块文件名", "Module filename"),
    AddModule => ("添加模块", "Add module"),
    CreateBatchExample => ("创建批量复制示例", "Create batch copy example"),
    RefreshModules => ("刷新模块", "Refresh modules"),
    DetachModule => ("移除引用", "Detach"),
    ModuleEnabled => ("启用", "Enable"),
    OpenConfigDir => ("打开配置文件夹", "Open Configuration Folder"),
    ResetConfig => ("重置为默认配置", "Reset to Defaults"),
    ResetHint => ("默认设置将替换当前草稿。点击保存配置后应用。", "Defaults replace the current draft. Save Settings to apply them."),
    CopyToml => ("复制 TOML", "Copy TOML"),
    ImportToml => ("TOML 导入", "Import TOML"),
    ConvertNss => ("从 .nss 转换", "Convert .nss"),
    NssConverted => ("已转换 .nss", ".nss converted"),
    TomlConfig => ("TOML 配置", "TOML configuration"),
    TomlPlaceholder => ("在这里粘贴 TOML，也可以载入当前草稿后编辑。", "Paste TOML here or load the current draft to edit it."),
    LoadDraft => ("载入当前草稿", "Load Current Draft"),
    ApplyToDraft => ("应用到草稿", "Apply to Draft"),
    Confirm => ("确认", "Confirm"),
    Cancel => ("取消", "Cancel"),
    DefaultsLoaded => ("已载入 Nilesoft 默认配置", "Nilesoft defaults loaded"),
    SaveToApply => ("保存配置后应用到资源管理器。", "Save Settings to apply them to Explorer."),
    OperationComplete => ("操作完成。", "Operation complete."),
    OpenConfigDirFailed => ("无法打开配置文件夹", "Could not open configuration folder"),
    TomlCopied => ("TOML 已复制", "TOML copied"),
    TomlPasteHint => ("可以粘贴到文本编辑器。", "Paste the configuration into a text editor."),
    CopyTomlFailed => ("无法复制 TOML", "Could not copy TOML"),
    GenerateTomlFailed => ("无法生成 TOML", "Could not generate TOML"),
    EmptyToml => ("请输入要导入的 TOML。", "Enter the TOML to import."),
    TomlDraftLoaded => ("TOML 已载入草稿", "TOML loaded into draft"),
    ReviewAndSave => ("检查实时预览后保存配置。", "Review the live preview and save your settings."),
    Saved => ("配置已保存", "Settings saved"),
    Applied => ("已应用到资源管理器菜单。", "Applied to the Explorer menu."),
    ResidentReloadFailed => ("已保存，但常驻运行时未应用新配置", "Saved, but the resident runtime did not apply the new settings"),
    SaveFailed => ("保存失败", "Could not save settings"),
    ReloadFailed => ("重新加载失败", "Could not reload settings"),
    Reloaded => ("已从磁盘重新加载", "Settings reloaded from disk"),
    DraftKept => ("Studio 中的未保存编辑已保留。", "Studio kept your unsaved edits."),
    ExplorerMenuUpdated => ("资源管理器菜单已更新。", "Explorer menu updated."),
    AremEnabled => ("Arem 已启用", "Arem enabled"),
    AremPaused => ("Arem 已暂停", "Arem paused"),
    EnablementHint => ("此设置立即生效。保存配置可在重启后保留设置。", "This takes effect immediately. Save Settings to retain it after restart."),
    ServicesUnavailable => ("部分后台服务不可用", "Some background services are unavailable"),
    OpenStudioFailed => ("无法打开 Arem Studio", "Could not open Arem Studio"),
    ReadConfigFailed => ("读取配置失败", "Could not read settings"),
    PopupFailed => ("无法打开浮动菜单", "Could not open the popup menu"),
    MissingPopupHandle => ("浮动菜单窗口缺少 Win32 句柄。", "The popup window has no Win32 handle."),
    CommandFailed => ("命令执行失败", "Could not run the command"),
    InvalidThemeNumbers => ("主题尺寸与不透明度必须是有限数值。", "Theme dimensions and opacity must be finite numbers."),

    // Built-in actions
    OpenStudio => ("打开 Arem Studio", "Open Arem Studio"),
    ReloadConfig => ("重新加载配置", "Reload Settings"),
    ToggleHiddenFiles => ("切换隐藏文件", "Toggle Hidden Files"),
    ToggleFileExtensions => ("切换文件扩展名", "Toggle File Extensions"),
    FileTools => ("文件管理", "File Tools"),
    ChangeExtension => ("更改扩展名…", "Change Extension…"),
    AddFilePrefix => ("批量添加文件名前缀…", "Add Filename Prefix…"),
    InstalledTools => ("已安装的工具", "Installed Tools"),
    NoTools => ("未在常用安装目录找到支持的工具", "No supported tools found in standard install locations"),
    AddFileSuffix => ("批量添加文件名后缀…", "Add Filename Suffix…"),
    ReplaceFilename => ("批量替换文件名文字…", "Replace Filename Text…"),
    NumberFiles => ("批量编号…", "Number Files…"),
    CopyToFolder => ("复制到文件夹…", "Copy to Folder…"),
    MoveToFolder => ("移动到文件夹…", "Move to Folder…"),
    OpenShortcutLocation => ("打开快捷方式目标位置", "Show Shortcut Target"),
    FileSha256 => ("计算 SHA-256…", "Calculate SHA-256…"),
    SelectAll => ("全选", "Select All"),
    SelectNone => ("取消全选", "Select None"),
    InvertSelection => ("反选", "Invert Selection"),
    CopyPaths => ("复制完整路径", "Copy Full Paths"),
    CopyPosixPaths => ("复制 POSIX 路径", "Copy POSIX Paths"),
    CopyFileNames => ("复制文件名", "Copy File Names"),

    // Argus / Arke redesigned Studio shell & section descriptions
    NavMenuGroup => ("菜单配置", "Menu"),
    NavAppearanceGroup => ("外观与体验", "Appearance"),
    NavSystemGroup => ("系统", "System"),
    SearchSettingsPlaceholder => ("搜索设置…", "Search settings…"),
    NoSettingsFound => ("未找到匹配的设置项", "No matching settings"),
    TogglePreview => ("显示或隐藏实时预览", "Toggle Live Preview"),
    HidePreview => ("收起预览", "Hide preview"),
    StatusEnabled => ("运行中", "Active"),
    StatusPaused => ("已暂停", "Paused"),
    ThemePresetsDesc => ("选择预设风格，或继续微调下方色彩与材质。", "Pick a starting look, or customize material and colors below."),
    MaterialAndSizeDesc => ("调整弹出菜单的窗口材质、阴影、圆角与排版尺寸。", "Configure popup backdrop material, shadow, radius, and sizing."),
    ShadowDesc => ("系统投影和圆角效果取决于 Windows，关闭投影时使用裁剪圆角。", "Windows controls shadow and corner rendering. With shadows off, corners use a window clip."),
    MenuColorsDesc => ("点选推荐强调色，或输入十六进制值精细定制界面色彩。", "Choose an accent preset or enter hex values to fine-tune colors."),
    QuickAccents => ("快捷强调色", "Quick accents"),
    MenuBehaviorDesc => ("控制右键弹出菜单的快捷图标栏与即时搜索行为。", "Control quick actions and instant search inside the context menu."),
    ShowQuickActionsDesc => ("在菜单顶部显示剪切、复制、粘贴等常用图标按钮。", "Show cut, copy, paste, and common icon actions at the top."),
    TypeToSearchDesc => ("打开右键菜单后直接键入关键词即可过滤菜单项。", "Start typing while the menu is open to filter items instantly."),
    IntegrationStatusDesc => ("检查当前用户的资源管理器 Hook、经典菜单及后台服务状态。", "Inspect current-user Explorer Hook, classic menu, and background services."),
    TaskbarAndBypass => ("任务栏与绕过快捷键", "Taskbar & Bypass"),
    TaskbarAndBypassDesc => ("配置任务栏空白处右键接管及临时回退原生菜单的快捷键。", "Configure empty-taskbar takeover and native menu bypass shortcuts."),
    ConfigAndMaintenance => ("配置文件与维护", "Configuration & Maintenance"),
    ConfigAndMaintenanceDesc => ("打开配置目录、导出备份或恢复 Nilesoft 默认预设。", "Open the config folder, export TOML, or restore defaults."),
    AdvancedDiagnostics => ("排除列表与响应统计", "Exclusions & Diagnostics"),
    AdvancedDiagnosticsDesc => ("排除特定进程或窗口类名，并查看最近菜单响应耗时。", "Exclude specific processes or window classes and inspect recent menu timings."),
    ImportTomlDesc => ("粘贴或载入当前草稿的 TOML 配置以批量编辑。", "Paste or load the current draft TOML for bulk editing."),
    QuickTemplatesDesc => ("一键插入常用自定义命令、子菜单或批量文件工具。", "Insert common commands, submenus, or batch file tools in one click."),
    BasicInfoDesc => ("设置菜单项名称、图标与适用上下文范围。", "Configure the item title, icon, and target context."),
    AdvancedSettings => ("高级条件与选项", "Advanced Conditions & Options"),
    AdvancedSettingsDesc => ("位置、副标题、目标类型、扩展名与 where 表达式。", "Position, subtitle, target types, extensions, and where expression."),
    QuickActionsDesc => ("管理菜单顶部的快捷图标栏及排重选项。", "Manage the top quick-action icon bar and deduplication."),
    NativeMenusDesc => ("隐藏、重命名、分组或重排资源管理器和第三方右键项。", "Hide, rename, group, or reorder Explorer and third-party menu items."),
    InspectorStatusIdle => ("未捕获快照", "No snapshot"),
    InspectorStatusArmed => ("等待右键菜单…", "Waiting for menu…"),
    InspectorStatusCaptured => ("已捕获快照", "Snapshot ready"),

    // Manual Studio updater
    SoftwareUpdates => ("软件更新", "Software Updates"),
    SoftwareUpdatesDesc => ("仅在你点击「检查更新」时联网访问 GitHub Releases；安装前使用内置公钥验证发布签名，并核对 SHA-256。", "Contacts GitHub Releases only when you click Check for updates. Arem checks the release signature with its built-in public key and verifies SHA-256 before installation."),
    CurrentVersion => ("当前版本", "Current version"),
    UpdateNotChecked => ("尚未检查更新。", "Not checked yet."),
    CheckForUpdates => ("检查更新", "Check for updates"),
    CheckingUpdates => ("正在检查更新…", "Checking for updates…"),
    UpToDate => ("已是最新版本", "You're up to date"),
    UpdateAvailable => ("发现新版本", "Update available"),
    DownloadAndInstall => ("下载并升级", "Download & install"),
    ReleaseNotes => ("发布说明", "Release notes"),
    DownloadingUpdate => ("正在下载并校验安装包…", "Downloading and verifying the installer…"),
    DownloadingHint => ("下载完成后会校验 SHA-256 与 PE 头；任何失败都会删除临时文件。", "SHA-256 and the PE header are checked after download; any failure deletes the temporary file."),
    UpdateInstalling => ("校验通过，正在启动安装程序…", "Verified. Launching the installer…"),
    UpdateNoInstaller => ("此版本未提供 Windows 安装包，请打开发布页手动下载。", "This release has no Windows installer. Open the release page to download it manually."),
    UpdateDraftWarning => ("存在未保存修改。请先保存或放弃草稿，再下载并升级。", "You have unsaved changes. Save or discard the draft before downloading and installing."),
    Retry => ("重试", "Retry"),
}

/// A bilingual runtime message that never depends on a UI string type.
///
/// `arem-app` converts this into its GPUI-facing `Message` with
/// `impl From<RuntimeMessage> for Message`, so both sides share one copy of the
/// translations and one formatting implementation.
#[derive(Clone, Debug)]
pub enum RuntimeMessage {
    Text(RuntimeText),
    Verbatim(Arc<str>),
    Bilingual { zh: Arc<str>, en: Arc<str> },
}

impl RuntimeMessage {
    pub fn bilingual(format: impl Fn(UiLocale) -> String) -> Self {
        Self::Bilingual {
            zh: format(UiLocale::ZhCn).into(),
            en: format(UiLocale::EnUs).into(),
        }
    }

    pub fn verbatim(text: impl Into<Arc<str>>) -> Self {
        Self::Verbatim(text.into())
    }

    /// Locale-resolved text borrowed from this message.
    pub fn get(&self, locale: UiLocale) -> &str {
        match self {
            Self::Text(text) => text.get(locale),
            Self::Verbatim(text) => text,
            Self::Bilingual { zh, en } => match locale {
                UiLocale::ZhCn => zh,
                UiLocale::EnUs => en,
            },
        }
    }
}

impl From<RuntimeText> for RuntimeMessage {
    fn from(text: RuntimeText) -> Self {
        Self::Text(text)
    }
}

impl From<String> for RuntimeMessage {
    fn from(text: String) -> Self {
        Self::Verbatim(text.into())
    }
}

impl From<&str> for RuntimeMessage {
    fn from(text: &str) -> Self {
        Self::Verbatim(text.into())
    }
}

impl From<Arc<str>> for RuntimeMessage {
    fn from(text: Arc<str>) -> Self {
        Self::Verbatim(text)
    }
}

pub fn option_labels<T, const N: usize>(
    locale: UiLocale,
    options: [(T, RuntimeText); N],
) -> [(T, &'static str); N] {
    options.map(|(value, text)| (value, text.get(locale)))
}

pub fn builtin_label(command: BuiltinCommand) -> RuntimeText {
    match command {
        BuiltinCommand::OpenStudio => RuntimeText::OpenStudio,
        BuiltinCommand::ReloadConfig => RuntimeText::ReloadConfig,
        BuiltinCommand::ToggleHiddenFiles => RuntimeText::ToggleHiddenFiles,
        BuiltinCommand::ToggleFileExtensions => RuntimeText::ToggleFileExtensions,
        BuiltinCommand::ChangeExtension => RuntimeText::ChangeExtension,
        BuiltinCommand::AddFilePrefix => RuntimeText::AddFilePrefix,
        BuiltinCommand::AddFileSuffix => RuntimeText::AddFileSuffix,
        BuiltinCommand::ReplaceFileText => RuntimeText::ReplaceFilename,
        BuiltinCommand::NumberFiles => RuntimeText::NumberFiles,
        BuiltinCommand::CopyToFolder => RuntimeText::CopyToFolder,
        BuiltinCommand::MoveToFolder => RuntimeText::MoveToFolder,
        BuiltinCommand::OpenShortcutLocation => RuntimeText::OpenShortcutLocation,
        BuiltinCommand::FileSha256 => RuntimeText::FileSha256,
        BuiltinCommand::SelectAll => RuntimeText::SelectAll,
        BuiltinCommand::SelectNone => RuntimeText::SelectNone,
        BuiltinCommand::InvertSelection => RuntimeText::InvertSelection,
        BuiltinCommand::RestartExplorer => RuntimeText::RestartExplorer,
        BuiltinCommand::CopyPaths => RuntimeText::CopyPaths,
        BuiltinCommand::CopyPosixPaths => RuntimeText::CopyPosixPaths,
        BuiltinCommand::CopyFileNames => RuntimeText::CopyFileNames,
        BuiltinCommand::OpenConfigDir => RuntimeText::OpenConfigDir,
        BuiltinCommand::ToggleDesktop => RuntimeText::ToggleDesktop,
        BuiltinCommand::MinimizeAll => RuntimeText::MinimizeAll,
        BuiltinCommand::UndoMinimizeAll => RuntimeText::UndoMinimizeAll,
        BuiltinCommand::CascadeWindows => RuntimeText::CascadeWindows,
        BuiltinCommand::ShowWindowsStacked => RuntimeText::ShowWindowsStacked,
        BuiltinCommand::ShowWindowsSideBySide => RuntimeText::ShowWindowsSideBySide,
    }
}

pub fn open_with_name(locale: UiLocale, name: &str) -> String {
    match locale {
        UiLocale::ZhCn => format!("用 {name} 打开"),
        UiLocale::EnUs => format!("Open with {name}"),
    }
}

pub fn selected_count(locale: UiLocale, count: usize) -> String {
    match locale {
        UiLocale::ZhCn => format!("已选择 {count} 个项目"),
        UiLocale::EnUs => format!("{count} items selected"),
    }
}

pub fn run_count(locale: UiLocale, count: usize) -> String {
    match locale {
        UiLocale::ZhCn => format!("{count} 次运行"),
        UiLocale::EnUs => format!("{count} runs"),
    }
}

pub fn enable_quick_action(locale: UiLocale, title: &str) -> String {
    match locale {
        UiLocale::ZhCn => format!("启用 {title}"),
        UiLocale::EnUs => format!("Enable {title}"),
    }
}

pub fn resident_version_mismatch(locale: UiLocale, resident: &str, studio: &str) -> String {
    match locale {
        UiLocale::ZhCn => format!(
            "正在运行的 arem-runtime.exe 版本为 {resident}，与当前 Arem Studio 版本 {studio} 不一致。请重新安装或更新后重启常驻运行时。"
        ),
        UiLocale::EnUs => format!(
            "The running arem-runtime.exe is version {resident}, which does not match this Arem Studio version {studio}. Reinstall or update, then restart the resident runtime."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_runtime_strings_have_distinct_nonempty_translations() {
        for &text in RuntimeText::ALL {
            let zh = text.get(UiLocale::ZhCn);
            let en = text.get(UiLocale::EnUs);
            assert!(!zh.trim().is_empty(), "{text:?} in Chinese");
            assert!(!en.trim().is_empty(), "{text:?} in English");
            assert_ne!(zh, en, "{text:?}");
        }
    }
}
