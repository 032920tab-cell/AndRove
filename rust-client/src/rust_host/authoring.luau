-- These helpers are private to the engine; never take a property name
-- from a caller for an engine write.
local fire, set, owned, internal = ...
local M = {}
local function is(obj,class)
    return typeof(obj)=="Instance" and obj:IsA(class)
end
function M.PGSIsEnabled() return true end

-- Directly constructed tweens have no goals. Use the same time source and
-- completion rules as TweenService even when no target is assigned.
local function tween(obj)
    local state=internal(obj)
    if not state.playback then
        local t=game:GetService("TweenService"):Create(obj.Instance,obj.TweenInfo,{})
        state.playback=t
        local done=t.Completed:Connect(function(status)
            if t.PlaybackState==status then set(obj,"PlaybackState",status) end
            fire(obj,"Completed",status)
        end)
        obj.Destroying:Connect(function() done:Disconnect(); t:Cancel() end)
    end
    return state.playback
end
for _,name in {"Play","Pause","Cancel"} do
    M[name]=function(obj)
        local t=tween(obj)
        t[name](t)
        set(obj,"PlaybackState",t.PlaybackState)
    end
end

function M.Sit(seat,h)
    assert(is(h,"Humanoid"),"Sit expects a Humanoid")
    if not owned(seat) or not owned(h) then
        error("Only the server may assign an occupant to a replicated seat",2)
    end
    if seat.Disabled or seat.Occupant or h.SeatPart or h.Health<=0 then return end
    local root=h.RootPart or (h.Parent and (h.Parent:FindFirstChild("HumanoidRootPart") or h.Parent:FindFirstChild("Torso")))
    if not is(root,"BasePart") then return end
    local weld=Instance.new("Weld")
    weld.Name="SeatWeld"
    weld.C0=CFrame.new(0,seat.Size.Y/2,0)
    weld.C1=CFrame.new(0,-root.Size.Y/2,0)
    weld.Part0,weld.Part1=seat,root
    weld.Parent=seat
    set(seat,"Occupant",h)
    set(h,"SeatPart",seat)
    set(h,"Sit",true)
    local listeners={}
    local function release()
        if not table.isfrozen(listeners) then
            table.freeze(listeners)
            for _,c in listeners do c:Disconnect() end
            if weld.Parent then weld:Destroy() end
            pcall(function()
                if seat.Occupant==h then set(seat,"Occupant",nil) end
            end)
            pcall(function()
                if h.SeatPart==seat then
                    set(h,"SeatPart",nil)
                    set(h,"Sit",false)
                    fire(h,"Seated",false,nil)
                end
            end)
        end
    end
    table.insert(listeners,weld.Destroying:Connect(release))
    table.insert(listeners,h.Destroying:Connect(release))
    table.insert(listeners,h:GetPropertyChangedSignal("Sit"):Connect(function() if not h.Sit then release() end end))
    table.insert(listeners,h:GetPropertyChangedSignal("Jump"):Connect(function() if h.Jump then release() end end))
    table.insert(listeners,seat:GetPropertyChangedSignal("Disabled"):Connect(function() if seat.Disabled then release() end end))
    fire(h,"Seated",true,seat)
end

local function label(d,l)
    assert(l~=Enum.RigLabel.Invalid and (l.Value>=30)==d:IsA("DigitsRigDescription"),"Invalid rig label")
    return l.Name
end
function M.GetR15JointLabels(d)
    local out=d:GetR15JointNames()
    for i,n in out do out[i]=Enum.RigLabel[n] end
    return out
end
function M.SetJoint(d,l,j)
    assert(j==nil or is(j,"Motor6D") or is(j,"Bone") or is(j,"AnimationConstraint"),"Expected a rig joint")
    d[label(d,l)]=j
end
function M.GetJoint(d,l) return d[label(d,l)] end
function M.SetTposeAdjustment(d,l,cf) d[label(d,l).."TposeAdjustment"]=cf end

function M.LoadFromModel(rig,model)
    assert(is(model,"Model"),"Expected Model")
    local joints,parents,names,pre,post,transforms,labels={},{},{},{},{},{},{}
    local incoming={}
    for _,j in model:GetDescendants() do
        if is(j,"Motor6D") and j.Part0 and j.Part1 and j.Part0:IsDescendantOf(model) and j.Part1:IsDescendantOf(model) then
            if incoming[j.Part1] then return false end
            incoming[j.Part1]=j
            table.insert(joints,j)
        end
    end
    if #joints==0 or #joints>1024 then return false end
    local index={}
    local function visit(j)
        if not j then return 0 end
        if index[j] then return index[j] end
        index[j]=-1
        local p=visit(incoming[j.Part0])
        if p<0 then return -1 end
        local i=#names+1
        names[i],parents[i],pre[i],post[i],transforms[i]=j.Part1.Name,p,j.C0,j.C1:Inverse(),j.Transform
        local ok,l=pcall(function() return Enum.RigLabel[(j.Name:gsub(" ",""))] end)
        labels[i]=if ok then l else Enum.RigLabel.Invalid
        index[j]=i
        return i
    end
    for _,j in joints do if visit(j)<0 then return false end end
    internal(rig).rig={GetNames=names,GetParents=parents,GetPreTransforms=pre,GetPostTransforms=post,GetTransforms=transforms,GetLabels=labels}
    return true
end
for _,name in {"GetNames","GetParents","GetPreTransforms","GetPostTransforms","GetTransforms","GetLabels"} do
    M[name]=function(d) local rig=internal(d).rig; return if rig then table.clone(rig[name]) else {} end
end

local defaults={GraphOutput={"Pose"},SpeedNode={"Pose"},MaskNode={"Pose"},OverNode={"Base","Overlay"},AddNode={"Base","Additive"},SubtractNode={"Base","Subtractive"}}
local function pins(node)
    local s=internal(node)
    if s.kind~=node.NodeType then
        s.kind=node.NodeType
        s.pins=table.clone(defaults[s.kind.Name] or {})
    end
    return s.pins
end
function M.GetOrderedInputPinNames(node) return table.clone(pins(node)) end
function M.SetOrderedInputPinNames(node,list)
    local old=pins(node)
    assert(#list<=256,"Too many input pins")
    local nextPins,seen={},{}
    local changed=#list~=#old
    for i=1,#list do
        local name=rawget(list,i)
        assert(type(name)=="string" and #name>0 and #name<=128 and not seen[name],"Invalid or duplicate pin name")
        nextPins[i],seen[name]=name,true
        changed=changed or old[i]~=name
    end
    if changed then internal(node).pins=nextPins; fire(node,"InputPinsChanged") end
end
function M.AddInputPin(node,pin)
    local list=M.GetOrderedInputPinNames(node)
    table.insert(list,pin)
    M.SetOrderedInputPinNames(node,list)
end
function M.RemoveInputPin(node,pin)
    local list=M.GetOrderedInputPinNames(node)
    local at=table.find(list,pin)
    if at then table.remove(list,at); M.SetOrderedInputPinNames(node,list) end
end

local function dictionary(input)
    local data,bytes={},0
    for k,v in next,input do
        assert(type(k)=="string" and #k>0 and (type(v)=="number" or type(v)=="boolean" or type(v)=="string"),"Invalid metadata entry")
        if type(v)=="number" then assert(math.abs(v)<math.huge,"Expected finite metadata number") end
        bytes+=#k+#tostring(v)
        assert(bytes<=16384,"Metadata too large")
        data[k]=v
    end
    return data
end
function M.GetMetadata(o) return table.clone(internal(o).metadata or {}) end
function M.SetMetadata(o,data) internal(o).metadata=dictionary(data) end
function M.SetExperimentalFeatures(o,data)
    local flags=dictionary(data)
    for _,flag in flags do assert(type(flag)=="boolean","Expected boolean feature flag") end
    internal(o).features=flags
end
function M.SetUserIdAccessList(o,list)
    local out,seen={},{}
    assert(#list<=1000,"Access list too large")
    for i=1,#list do
        local id=rawget(list,i)
        assert(type(id)=="number" and id%1==0 and math.abs(id)<2^53,"Invalid user id")
        if not seen[id] then table.insert(out,id); seen[id]=true end
    end
    internal(o).ids=out
end
function M.GetUserIdAccessList(o) return table.clone(internal(o).ids or {}) end

local function lines(o,points,path,loop)
    local n=#points
    assert(n<=16384 and n>=2 and (path or n%2==0),"Invalid point count")
    for i=1,n do assert(typeof(rawget(points,i))=="Vector3","Expected Vector3 points") end
    local s=internal(o)
    local out=s.lines or {}
    local count=if path then 2*(n-1+(if loop then 1 else 0)) else n
    assert(#out+count<=32768,"Too many line segments")
    for i=1,n-1,if path then 1 else 2 do
        table.insert(out,points[i]); table.insert(out,points[i+1])
    end
    if path and loop then table.insert(out,points[n]); table.insert(out,points[1]) end
    s.lines=out
end
function M.AddLine(o,a,b) lines(o,{a,b},false,false) end
function M.AddLines(o,p) lines(o,p,false,false) end
function M.AddPath(o,p,loop) lines(o,p,true,loop) end
function M.AddText(o,point,text,size)
    local s=internal(o)
    local labels=s.labels or {}
    assert(#labels<256 and #text<=1024 and (size or 12)>0,"Invalid label")
    table.insert(labels,{point,text,size or 12})
    s.labels=labels
end
function M.Clear(o) local s=internal(o); s.lines=nil; s.labels=nil end
function M.SetPrimaryPart(folder,p)
    assert(p==nil or (is(p,"BasePart") and p:IsDescendantOf(folder)),"Expected a part in the generated folder")
    internal(folder).primary=p
end
function M.GetSchema(o)
    local out={Name=o.SchemaName,Fields={}}
    for _,item in o:GetChildren() do
        if item:IsA("ValueBase") then out.Fields[item.Name]=typeof(item.Value) end
    end
    return out
end
return M
