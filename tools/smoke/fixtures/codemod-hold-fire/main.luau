-- SPDX-License-Identifier: GPL-3.0-or-later
-- Ordered to fight the player: once while its fire is held, once after.
local actor
local elapsed, step, held = 0, 0, nil

local function fights()
    return script.call("IsInCombat", actor) ~= 0
end

local function order()
    script.call("StartCombat", actor, { { form = refs.player() } })
end

function on_init()
    events.subscribe("tick")
end

function on_event(kind, event)
    if kind ~= "tick" or step == 4 then return end
    elapsed += event.dt
    if step == 0 and elapsed >= 3 then
        local p = refs.position(refs.player())
        actor = assert(content.spawn_world_ref({
            base = 0x0010FD30, position = { x = p.x, y = p.y + 300, z = p.z },
            rotation = { x = 0, y = 0, z = math.pi },
        })).ref_id
        step = 1
    elseif step == 1 and refs.is_3d_loaded(actor) then
        script.call("SetHoldFire", actor, { 1 })
        order()
        step, elapsed = 2, 0
    elseif step == 2 and elapsed >= 2 then
        held = fights()
        script.call("SetHoldFire", actor, { 0 })
        order()
        step, elapsed = 3, 0
    elseif step == 3 and elapsed >= 1 then
        log.info("fights while held: " .. tostring(held) .. ", after: " .. tostring(fights()))
        step = 4
    end
end
