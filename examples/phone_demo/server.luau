--!nonstrict
-- phone_demo server: one round trip, the way an app asks the server. The
-- client's ping carries nothing; the server answers with what it knows and
-- limits how often (a phone row can be chosen as fast as a key repeats).

local lastPing: { [number]: number } = {}

net.on("phone_demo:ping", function(src: number)
    local t = now()
    if lastPing[src] and t - lastPing[src] < 1 then
        return
    end
    lastPing[src] = t
    net.emit(src, "phone_demo:pong", { time = os.date("%H:%M:%S"), players = #players() })
end)

on("player_left", function(p)
    if type(p) == "table" and type(p.id) == "number" then
        lastPing[p.id] = nil
    end
end)
