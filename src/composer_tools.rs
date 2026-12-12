use crate::i18n::text as tr;

use gpui::{Anchor, Context, IntoElement, prelude::*, px};
use gpui_component::{
    Disableable,
    button::{Button, ButtonVariants},
    menu::DropdownMenu,
};

use crate::{icons, style::MUTED};

use super::{Desktop, svg_symbol, tab_view::menu_item};

impl Desktop {
    pub(super) fn composer_tools(
        &self,
        may_edit_files: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let desktop = cx.entity().downgrade();
        let online = self.out.is_some();
        let room = self.active_room().is_some();
        let can_reference = online && self.active_workspace_scope().is_some();
        let pick_cwd = self.can_pick_cwd();
        Button::new("composer-tools")
            .ghost()
            .compact()
            .size(px(24.))
            .p_0()
            .disabled(!may_edit_files)
            .tooltip(if room {
                tr("添加附件")
            } else {
                tr("添加附件或引用")
            })
            .child(svg_symbol(icons::PLUS, 13., MUTED))
            .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, _| {
                let menu = menu
                    .min_w(px(220.))
                    .label(tr("附件"))
                    .item(menu_item(
                        &desktop,
                        tr("上传文件或图片…"),
                        icons::FILE_TEXT,
                        true,
                        |this, _, cx| this.pick_files(cx),
                    ))
                    .item(menu_item(
                        &desktop,
                        tr("粘贴剪贴板图片"),
                        icons::CLIPBOARD,
                        true,
                        |this, _, cx| this.paste_clipboard_image(cx),
                    ));
                if room {
                    return menu.item(menu_item(
                        &desktop,
                        tr("粘贴文件"),
                        icons::FILE_TEXT,
                        true,
                        |this, _, cx| this.paste_room_files(cx),
                    ));
                }
                let menu = if pick_cwd {
                    menu.separator().item(menu_item(
                        &desktop,
                        tr("更改工作目录…"),
                        icons::FOLDER_OPENED,
                        true,
                        |this, window, cx| this.open_cwd_picker(window, cx),
                    ))
                } else {
                    menu
                };
                menu.separator()
                    .label(tr("工作区引用"))
                    .item(menu_item(
                        &desktop,
                        tr("引用远程文件"),
                        icons::FILE_TEXT,
                        can_reference,
                        |this, window, cx| this.add_reference_prefix("@file:", window, cx),
                    ))
                    .item(menu_item(
                        &desktop,
                        tr("引用远程文件夹"),
                        icons::FOLDER_OPEN,
                        can_reference,
                        |this, window, cx| this.add_reference_prefix("@folder:", window, cx),
                    ))
                    .separator()
                    .item(menu_item(
                        &desktop,
                        tr("命令与技能"),
                        icons::TERMINAL,
                        online,
                        |this, window, cx| this.open_slash_picker(window, cx),
                    ))
            })
    }
}
