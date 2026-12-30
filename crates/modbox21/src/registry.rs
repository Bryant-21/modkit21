use toolkit_shell::registry::WorkspaceSpec;

pub const WORKSPACES: &[WorkspaceSpec] = &[
    WorkspaceSpec {
        id: "mod_builder",
        factory: |_| Box::new(app_builder::ModBuilderWorkspace::default()),
    },
    WorkspaceSpec {
        id: "mod_manager",
        factory: |_| Box::new(app_mod_manager::workspace::ModManagerWorkspace::for_app()),
    },
    WorkspaceSpec {
        id: "esp_editor",
        factory: |_| Box::new(app_esp_editor::EspEditorWorkspace::default()),
    },
    WorkspaceSpec {
        id: "nif",
        factory: |settings| app_editor::workspace::workspace(settings),
    },
    WorkspaceSpec {
        id: "papyrus",
        factory: |settings| app_papyrus::workspace(settings),
    },
    WorkspaceSpec {
        id: "palette",
        factory: app_palette::workspace,
    },
    WorkspaceSpec {
        id: "materials",
        factory: app_materials::workspace,
    },
    WorkspaceSpec {
        id: "mat_copier",
        factory: app_tools::workspaces::mat_copier,
    },
    WorkspaceSpec {
        id: "mat_v22_upgrader",
        factory: app_tools::workspaces::mat_v22_upgrader,
    },
    WorkspaceSpec {
        id: "texture_upgrader",
        factory: app_tools::workspaces::texture_upgrader,
    },
    WorkspaceSpec {
        id: "dds_inspector",
        factory: app_tools::workspaces::dds_inspector,
    },
    WorkspaceSpec {
        id: "dds_png",
        factory: app_tools::workspaces::dds_png,
    },
    WorkspaceSpec {
        id: "dds_resizer",
        factory: app_tools::workspaces::dds_resizer,
    },
    WorkspaceSpec {
        id: "color_report",
        factory: app_tools::workspaces::color_report,
    },
    WorkspaceSpec {
        id: "image_utils",
        factory: app_tools::workspaces::image_utils,
    },
    WorkspaceSpec {
        id: "img_upscaler",
        factory: app_tools::workspaces::img_upscaler,
    },
    WorkspaceSpec {
        id: "img_quantizer",
        factory: app_tools::workspaces::img_quantizer,
    },
    WorkspaceSpec {
        id: "voice_changer",
        factory: app_voice_changer::workspace,
    },
    WorkspaceSpec {
        id: "voice_browser",
        factory: app_voice_browser::workspace,
    },
    WorkspaceSpec {
        id: "audio_extractor",
        factory: app_tools::workspaces::audio_extractor,
    },
    WorkspaceSpec {
        id: "gun_fire",
        factory: app_tools::workspaces::gun_fire,
    },
    WorkspaceSpec {
        id: "laser_beam",
        factory: app_tools::workspaces::laser_beam,
    },
    WorkspaceSpec {
        id: "weight_painter",
        factory: app_weight_painter::workspace,
    },
    WorkspaceSpec {
        id: "cloth_maker",
        factory: app_cloth_maker::workspace::workspace,
    },
    WorkspaceSpec {
        id: "swf",
        factory: app_swf_editor::workspace::workspace,
    },
    WorkspaceSpec {
        id: "bone_editor",
        factory: app_bone_editor::workspace::workspace,
    },
    WorkspaceSpec {
        id: "aligner",
        factory: app_aligner::workspace::workspace,
    },
    WorkspaceSpec {
        id: "behavior",
        factory: app_behaivor::workspace::workspace,
    },
    WorkspaceSpec {
        id: "annotation_extract",
        factory: app_tools::workspaces::annotation_extract,
    },
    WorkspaceSpec {
        id: "hkx_viewer",
        factory: app_tools::workspaces::hkx_viewer,
    },
    WorkspaceSpec {
        id: "hkx_packer",
        factory: app_tools::workspaces::hkx_packer,
    },
    WorkspaceSpec {
        id: "hkx_converter",
        factory: app_tools::workspaces::hkx_converter,
    },
    WorkspaceSpec {
        id: "nif_validation_report",
        factory: app_tools::workspaces::nif_validation_report,
    },
    WorkspaceSpec {
        id: "nif_collision",
        factory: app_tools::workspaces::nif_collision,
    },
    WorkspaceSpec {
        id: "nif_fbx",
        factory: app_tools::workspaces::nif_fbx,
    },
    WorkspaceSpec {
        id: "worldspace_export",
        factory: app_tools::workspaces::worldspace_export,
    },
    WorkspaceSpec {
        id: "world_viewer",
        factory: app_world_viewer::workspace,
    },
    WorkspaceSpec {
        id: "lodgen",
        factory: |settings| app_lodgen::workspace(settings),
    },
    WorkspaceSpec {
        id: "previs",
        factory: |settings| app_previs::workspace(settings),
    },
    WorkspaceSpec {
        id: "bsa_viewer",
        factory: |settings| app_bsa_viewer::workspace(settings),
    },
    WorkspaceSpec {
        id: "subgraph_maker",
        factory: app_tools::workspaces::subgraph_maker,
    },
    WorkspaceSpec {
        id: "bsa_extractor",
        factory: app_tools::workspaces::bsa_extractor,
    },
    WorkspaceSpec {
        id: "mass_bsa",
        factory: app_tools::workspaces::mass_bsa,
    },
    WorkspaceSpec {
        id: "playstation_converter",
        factory: app_tools::workspaces::playstation_converter,
    },
    WorkspaceSpec {
        id: "archlist_creator",
        factory: app_tools::workspaces::archlist_creator,
    },
    WorkspaceSpec {
        id: "folder_renamer",
        factory: app_tools::workspaces::folder_renamer,
    },
    WorkspaceSpec {
        id: "modlist_merger",
        factory: app_tools::workspaces::modlist_merger,
    },
    WorkspaceSpec {
        id: "verified_creations",
        factory: app_tools::workspaces::verified_creations,
    },
    WorkspaceSpec {
        id: "catalog_editor",
        factory: app_tools::workspaces::catalog_editor,
    },
    #[cfg(feature = "re_db")]
    WorkspaceSpec {
        id: "re_db",
        factory: app_re_db::workspace,
    },
    WorkspaceSpec {
        id: "vehicle_maker",
        factory: app_vehicle_maker::workspace::workspace,
    },
    WorkspaceSpec {
        id: "poi_editor",
        factory: app_poi_editor::workspace,
    },
];
