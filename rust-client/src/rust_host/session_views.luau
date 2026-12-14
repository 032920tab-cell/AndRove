local _,_,_,state,_,read=...
local M={}
local function uid(id)
    if typeof(id)=="User" then
        assert(id.DomainId==game.GameId,"User belongs to another experience")
        id=id.Id
    end
    assert(type(id)=="number" and id%1==0 and math.abs(id)<2^53,"Expected a user id")
    return id
end
local function member(user)
    return game:GetService("Players"):GetPlayerByUserId(uid(user))
end
local function player(p)
    assert(typeof(p)=="Instance" and p:IsA("Player"),"Expected a Player")
    return p.UserId
end
local function localPlayer(p)
    assert(p==game:GetService("Players").LocalPlayer,"Expected the local player")
    return player(p)
end
function M.GetFriendsInServerAsync(p)
    local found={}
    for _,v in game:GetService("Players"):GetPlayers() do
        if v~=p and p:IsFriendsWithAsync(v.UserId) then table.insert(found,v) end
    end
    return found
end
local function online(p,limit,here)
    assert(limit>=0 and limit<=200,"maxFriends must be between 0 and 200")
    local list,seen={},{}
    local function add(row)
        if #list>=limit or seen[row.VisitorId] then return end
        seen[row.VisitorId]=true
        table.insert(list,row)
    end
    local extra=read(if here then "friendsInUniverse" else "friendsOnline",p.UserId)
    for _,row in extra or {} do add(row) end
    for _,v in M.GetFriendsInServerAsync(p) do
        add({VisitorId=v.UserId,UserName=v.Name,DisplayName=v.DisplayName,IsOnline=true,PlaceId=game.PlaceId,LocationType=4})
    end
    return list
end
function M.GetFriendsInUniverseAsync(p) return online(p,200,true) end
function M.GetFriendsOnlineAsync(p,max) return online(p,max or 200,false) end
function M.GetFriendsWhoPlayedAsync(p)
    local history=read("friendsWhoPlayed",p.UserId)
    if history then return history end
    local players={}
    for _,v in M.GetFriendsInServerAsync(p) do table.insert(players,v.UserId) end
    return players
end
function M.GetJoinData(p)
    local record=read("joinData",p.UserId) or {}
    -- Teleport data belongs to the server and TeleportService.
    record.TeleportData=nil
    return record
end
function M.AddReplicationFocus(p,part)
    -- The client does not change the server's focus set.
    assert(typeof(part)=="Instance" and part:IsA("BasePart"),"Expected BasePart")
end
M.RemoveReplicationFocus=M.AddReplicationFocus
function M.GetCountryRegionForPlayerAsync(_,p)
    local code=read("region",player(p))
    assert(type(code)=="string" and code:match("^%a%a$"),"Country or region unavailable for this player")
    return string.upper(code)
end
function M.GetProfileConfigurationFromUserIdAsync(_,user)
    local profile=read("profile",uid(user))
    assert(profile,"Profile configuration unavailable")
    return profile
end
function M.GetLogHistoryAsync(o,user)
    local p=member(user)
    assert(p and p==game:GetService("Players").LocalPlayer and read("teamTest")==true,"Log history requires a local Team Test session")
    return o:GetLogHistory()
end
function M.GetDeviceCameraCFrame(_,p)
    p=p or game:GetService("Players").LocalPlayer
    local cf=p and read("deviceCamera",player(p))
    return if typeof(cf)=="CFrame" then cf else CFrame.identity
end
function M.GetCurrentPlayers(o)
    local list={}
    for _,i in o:GetChildren() do
        if i:IsA("ObjectValue") and i.Name=="CurrentPlayer" and i.Value and i.Value:IsA("Player") then table.insert(list,i.Value) end
    end
    return list
end

local function awards(o,user,ids,details)
    user=uid(user)
    assert(user==game:GetService("Players").LocalPlayer.UserId,"Badges may be checked only for the local player")
    local result,seen={},{}
    local limit=if details then 100 else 10
    assert(#ids<=limit,"Maximum "..limit.." badges per request")
    for i=1,#ids do
        local id=rawget(ids,i)
        assert(type(id)=="number" and id%1==0 and id>0,"Expected positive badge id")
        if not seen[id] then
            seen[id]=true
            local award=read("badges",user,id)
            if type(award)=="number" or award==true or (award==nil and o:UserHasBadgeAsync(user,id)) then
                if details then
                    assert(type(award)=="number","Badge award date unavailable")
                    table.insert(result,{BadgeId=id,AwardedDate=DateTime.fromUnixTimestamp(award)})
                else
                    table.insert(result,id)
                end
            end
        end
    end
    return result
end
function M.CheckUserBadgesAsync(o,user,ids) return awards(o,user,ids,false) end
function M.GetUserBadgesAsync(o,user,ids) return awards(o,user,ids,true) end
function M.CanUserChatAsync(_,id)
    assert(member(id),"Player not in this server")
    return read("canChat",uid(id))==true
end
function M.CanUsersChatAsync(o,a,b)
    local aok,bok=M.CanUserChatAsync(o,a),M.CanUserChatAsync(o,b)
    return aok and bok and read("chatPair",uid(a),uid(b))==true
end
function M.CanUsersDirectChatAsync(o,from,ids)
    assert(#ids<=200,"Too many recipients")
    local ok=M.CanUserChatAsync(o,from)
    local result={}
    for _,id in ids do
        if ok and member(id) and M.CanUsersChatAsync(o,from,id) and read("directChat",uid(from),uid(id))==true then
            table.insert(result,id)
        end
    end
    return result
end
function M.GetPlayersByPartyId(_,id)
    local list={}
    if id~="" then
        for _,p in game:GetService("Players"):GetPlayers() do
            local ok,current=pcall(function() return p.PartyId end)
            if (ok and current==id) or read("partyId",p.UserId)==id then table.insert(list,p) end
        end
    end
    return list
end
function M.GetPartyAsync(o,id)
    local roster=read("party",id)
    if roster then return roster end
    roster={}
    for _,p in M.GetPlayersByPartyId(o,id) do table.insert(roster,{UserId=p.UserId}) end
    return roster
end
function M.GetUpcomingExperienceEventsAsync()
    local list=read("upcomingEvents") or {}
    local out={}
    for _,e in list do
        if type(e.EndTime)~="number" or e.EndTime>=os.time() then table.insert(out,e) end
    end
    return out
end
function M.GetExperienceEventAsync(_,id)
    for _,e in read("upcomingEvents") or {} do if (e.Id or e.EventId)==id then return e end end
    return read("experienceEvent",id)
end
function M.GetEventRsvpStatusAsync(_,id) return Enum.RsvpStatus[read("rsvp",id) or "None"] end
function M.CanSendCallInviteAsync(_,p) return read("callInvites",localPlayer(p))==true end
function M.ShowSelfView(o,position)
    local s=state(o)
    s.visible=true
    if position and position~=Enum.SelfViewPosition.LastPosition then s.position=position end
end
function M.HideSelfView(o) state(o).visible=false end
function M.GetTextSizeOffsetAsync(_,size,font)
    assert(typeof(font)=="Font" and size>0,"Expected a positive font size and Font")
    local factor=({1,1.15,1.3,1.5})[game:GetService("GuiService").PreferredTextSize.Value] or 1
    return math.round(size*factor)-size
end

-- Only categories actually measured by this process are included.
function M.GetMemoryCategoryNames() return {"LuaHeap","ProcessOther"} end
function M.GetMemoryUsageMbAllCategories() return read("runtime.memory") end
function M.GetMemoryUsageMbAllCategoriesFiltered(o,dm,vm)
    if dm>0 or vm>0 then return {0,0} end
    return M.GetMemoryUsageMbAllCategories(o)
end
function M.GetMemoryUsageMbFiltered(o,dm,vm)
    local values=M.GetMemoryUsageMbAllCategoriesFiltered(o,dm,vm)
    return values[1]+values[2]
end
function M.SetHarmonyMemoryTarget(o,mb)
    assert(mb>0,"Expected a positive budget")
    state(o).target=mb
end
function M.ResetHarmonyMemoryTarget(o) state(o).target=nil end
function M.GetHarmonyQualityLevel(o)
    local target=state(o).target
    if not target then return 0 end
    return math.clamp(math.floor(target*10/math.max(1,M.GetMemoryUsageMbFiltered(o,0,0))),1,10)
end
return M
