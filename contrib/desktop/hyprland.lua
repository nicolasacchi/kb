-- Into ~/.config/hypr/hyprland.lua (on Omarchy: bindings.lua beside it).
-- Take only the lines you want.

-- One key: go to who has waited for you the longest.
hl.bind("SUPER + ALT + N", hl.dsp.exec_cmd("~/.config/kb-desktop/kb-next-hyprland.sh"))

-- The window of the project "shop" goes to workspace 3. One block for each
-- project. Hyprland chooses the workspace when the window opens and has no title
-- yet, so this goes by the class, which Chromium makes from the address. Read the
-- exact one with: hyprctl clients
-- Open it with: chromium --app=http://localhost:4000/w/p/shop
-- A named group: /w/g/<group id>, and that id in the class. The rule is applied
-- once, when the window opens: it does not move a window later.
hl.window_rule({
    match = { class = "^chrome-localhost__w_p_shop-Default$" },
    workspace = "3",
})

-- A click on a notification takes you to its window. This is for all programs.
-- Omarchy has it already.
hl.config({ misc = { focus_on_activate = true } })
