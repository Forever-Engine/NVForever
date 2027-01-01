-- SPDX-License-Identifier: GPL-3.0-or-later
local asked = false

function on_init()
    events.subscribe("tick")
end

function on_event(kind)
    if kind ~= "tick" or asked then return end
    asked = true
    local refused = not pcall(script.call, "SetShownWords", nil, { "no rule" })
    script.call("SetShownWords", nil, { "*|Zyxwv|Abcde\n*|Turbo mode|gentle mode" })
    log.info("asked, a bad text refused: " .. tostring(refused))
end
