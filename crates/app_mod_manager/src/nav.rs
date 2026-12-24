#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    #[default]
    Library,
    Settings,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Dialog {
    #[default]
    None,
    Setup,
    Import,
    Install,
    InstallDetails,
    Stage,
    CopySources,
    Profiles,
    NewProfile,
    NewGroup,
    RenameProfile,
    DeleteProfile,
    RemovedProfiles,
    ProfileConfiguration,
    ProfileBackups,
    ProfileTransfers,
    Overwrite,
    SaveCopy,
    SourceSaves,
    SavePlugins,
    SaveBackups,
    BackupDeletion,
    Categories,
    Recovery,
    Executables,
    Columns,
    Shortcuts,
    DownloadJobs,
    DownloadDestination,
    BrowserDownloadDestination,
    Migration,
    InstallMapping,
    InstallSources,
    Launch,
    UnsavedPlugins,
    RuntimeSetup,
    Targets,
    F4seRoot,
    Customize,
    Files,
    OwnedPluginFile,
    EditPluginPriority,
    EditModField,
    RenameModTitle,
    RenameGroup,
    CreateEmptyMod,
    RemoveOwnedMod,
    RemoveReferences,
    SourceMetadataNotices,
    RelinkSource,
    RefreshSourceMetadata,
    NexusAccountRequest,
    NexusBatchReview,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavRequest {
    Page(Page),
    Dialog(Dialog),
    Nexus,
}

#[derive(Debug, Default)]
pub struct Nav {
    pub request: Option<NavRequest>,
    pub page: Page,
    pub dialog: Dialog,
    pub focus_page: Page,
    pub settings_tab: String,
}
