-- SPDX-License-Identifier: GPL-3.0-or-later
-- The smoke scenario codemod-pivot-target: one named part turns to a target, then towards a
-- target past its stop. The angle is logged on the way and where it stops.

local PLAYER = 0x14
local PART = "arm"
local RATE = 0.5 -- radians a second
local LOWER, UPPER = -0.6, 1.2
-- The second target lies past the upper stop.
local LEGS = { { name = "turn", target = 1.0 }, { name = "limit", target = 3.0 } }
local READ_EVERY = 0.2
-- Readings of an unchanged angle after which the part has stopped.
local STILL = 3

local vehicle = nil
local stood = 0
local wait = 1
local leg = 0
local clock, next_read, angle, readings, still, moved_at = 0, 0, 0, 0, 0, 0

-- The answer is the angle before this call takes effect, so the same target sent again
-- reads the angle and changes nothing.
local function ask()
    local at, err = vehicles.set_pivot_target(vehicle, PART, {
        pitch = false, lower = LOWER, upper = UPPER, rate = RATE, target = LEGS[leg].target,
    })
    if at == nil then
        log.info("refused: " .. tostring(err and err.code))
        leg = #LEGS + 1
    end
    return at
end

local function begin_leg()
    leg += 1
    if leg > #LEGS then
        log.info("done")
        return
    end
    clock, next_read, readings, still, moved_at = 0, READ_EVERY, 0, 0, 0
    local at = ask()
    if at ~= nil then
        angle = at
        log.info(string.format("%s: starts at %.3f", LEGS[leg].name, at))
    end
end

local function read()
    local at = ask()
    if at == nil then return end
    local name = LEGS[leg].name
    if math.abs(at - angle) > 0.00001 then
        readings += 1
        log.info(string.format("%s: reading %d: %.3f after %.3f", name, readings, at, angle))
        angle, still, moved_at = at, 0, clock
        return
    end
    still += 1
    if still == STILL then
        log.info(string.format("%s: stopped at %.3f after %.2f s", name, at, moved_at))
        begin_leg()
    end
end

function on_init()
    assert(vehicles.define_vehicle({
        vehicle_key = "turntable",
        name = "Turntable",
        asset = "assets/turntable.gltf",
        drive_kind = "wheeled",
        mass = 500,
        half_extents = { x = 30, y = 30, z = 15 },
        wheels = {},
        seats = { { role = "driver", local_pos = { x = 0, y = 0, z = 20 }, exit_offset = { x = 80, y = 0, z = 0 } } },
    }))
    assert(events_v02.subscribe("movement-tick"))
end

-- One movement-tick of the player a physics step, `dt` its length.
function on_event_v02(kind, data)
    if kind ~= "movement-tick" or data.actor ~= PLAYER or leg > #LEGS then return end
    if vehicle == nil then
        stood = if data.grounded then stood + data.dt else 0
        if stood < 1 then return end
        local at = data.feet
        local made, err = vehicles.spawn_vehicle("turntable", { x = at.x, y = at.y + 260, z = at.z + 60 })
        if made == nil then
            log.info("not spawned: " .. tostring(err and err.code))
            leg = #LEGS + 1
            return
        end
        vehicle = made
    elseif leg == 0 then
        -- Time to fall to the ground.
        wait -= data.dt
        if wait <= 0 then begin_leg() end
    else
        clock += data.dt
        if clock >= next_read then
            next_read = clock + READ_EVERY
            read()
        end
    end
end
