local fire, set, owned, state = ...
local M = {}
local function base(p)
    return typeof(p)=="Instance" and p:IsA("BasePart")
end
local function selected(items)
    local list,seen={},{}
    local function add(p)
        if base(p) and not seen[p] then
            seen[p]=true
            table.insert(list,p)
        end
    end
    for _,item in ipairs(items) do
        assert(typeof(item)=="Instance","Expected Instances")
        add(item)
        if not base(item) then
            for _,p in item:GetDescendants() do add(p) end
        end
    end
    return list,seen
end
local function near(part)
    return workspace:GetPartBoundsInBox(part.CFrame,part.Size+Vector3.one*0.002)
end
local function linked(a,b)
    for _,joint in a:GetJoints() do
        if not joint:IsA("NoCollisionConstraint") and (joint.Part0==b or joint.Part1==b) then return true end
    end
    return false
end
local function connectable(a,b)
    local direction=a.CFrame:PointToObjectSpace(b.Position)
    local n=direction/a.Size
    local x,y,z=math.abs(n.X),math.abs(n.Y),math.abs(n.Z)
    local face
    if x>=y and x>=z then face=n.X>0 and "Right" or "Left"
    elseif y>=z then face=n.Y>0 and "Top" or "Bottom"
    else face=n.Z>0 and "Back" or "Front" end
    return a[face.."Surface"]~=Enum.SurfaceType.Smooth and a[face.."Surface"]~=Enum.SurfaceType.SmoothNoOutlines
end
function M.JoinToOutsiders(ws,objects,mode)
    if mode==Enum.JointCreationMode.None then return end
    local parts,inside=selected(objects)
    for _,a in parts do
        if not owned(a) or not a:IsDescendantOf(ws) then continue end
        for _,b in near(a) do
            if inside[b] or not owned(b) or linked(a,b) then continue end
            if mode==Enum.JointCreationMode.Surface and not (connectable(a,b) or connectable(b,a)) then continue end
            local joint=Instance.new("Weld")
            joint.Part0,joint.Part1=a,b
            joint.C0=a.CFrame:ToObjectSpace(b.CFrame)
            joint.Parent=a
        end
    end
end
function M.UnjoinFromOutsiders(_,objects)
    local parts,inside=selected(objects)
    for _,a in parts do
        for _,joint in a:GetJoints() do
            if owned(joint) and (joint:IsA("JointInstance") or joint:IsA("WeldConstraint"))
                and joint.Part0 and joint.Part1 and not (inside[joint.Part0] and inside[joint.Part1]) then
                joint:Destroy()
            end
        end
    end
end
function M.CalculateConstraintsToPreserve(_,src,dest,options)
    assert(base(src),"Expected a source BasePart")
    options=options or {}
    local tolerance=options.tolerance or 0.01
    assert(type(tolerance)=="number" and tolerance>=0,"Invalid tolerance")
    local mode=options.weldConstraintPreserve or Enum.WeldConstraintPreserve.All
    local out={}
    for _,b in ipairs(dest) do assert(base(b),"Expected destination BaseParts") end
    local function closest(point)
        local best,dist=nil,math.huge
        for _,b in ipairs(dest) do
            local d=(b:GetClosestPointOnSurface(point)-point).Magnitude
            if d<dist then best,dist=b,d end
        end
        return best,dist
    end
    for _,att in src:GetChildren() do
        if not att:IsA("Attachment") then continue end
        local point=att.WorldPosition
        local candidate,dist=closest(point)
        if dist>(src:GetClosestPointOnSurface(point)-point).Magnitude+tolerance then candidate=nil end
        local items=att:GetConstraints()
        if #items==0 then
            table.insert(out,{Attachment=att,AttachmentParent=options.dropAttachmentsWithoutConstraints==false and candidate or nil})
        else
            for _,joint in items do
                table.insert(out,{Attachment=att,Constraint=joint,AttachmentParent=candidate,ConstraintParent=candidate})
            end
        end
    end
    for _,joint in src:GetJoints() do
        local name=joint.ClassName
        if name~="WeldConstraint" and name~="NoCollisionConstraint" then continue end
        local first=joint.Part0==src
        local other=first and joint.Part1 or joint.Part0
        local candidate=closest(other and other.Position or src.Position)
        if name=="WeldConstraint" and (mode==Enum.WeldConstraintPreserve.None
            or (mode==Enum.WeldConstraintPreserve.Touching and candidate and not table.find(near(candidate),other))) then
            candidate=nil
        end
        local row={[name]=joint,[name.."Parent"]=candidate}
        if first then row[name.."Part0"]=candidate; row[name.."Part1"]=other
        else row[name.."Part1"]=candidate; row[name.."Part0"]=other end
        table.insert(out,row)
    end
    return out
end

function M.MouseDown(obj,part,point,items)
    assert(base(part) and owned(part),"Expected a local BasePart")
    local parts,inside=selected(items)
    assert(inside[part],"Missing mouse part in drag selection")
    for _,p in parts do assert(owned(p),"Expected local BaseParts") end
    state(obj).drag={parts=parts,anchor=part.CFrame:PointToWorldSpace(point)}
end
function M.MouseMove(obj,ray)
    local drag=assert(state(obj).drag,"Call MouseDown first")
    if ray.Direction.Magnitude==0 then return end
    local v=ray.Direction.Unit
    local target=ray.Origin+v*math.max(0,v:Dot(drag.anchor-ray.Origin))
    local delta=target-drag.anchor
    if not drag.active and delta.Magnitude<0.01 then return end
    drag.active=true
    local frames={}
    for i,p in drag.parts do frames[i]=p.CFrame+delta end
    for i,p in drag.parts do p.CFrame=frames[i] end
    drag.anchor=target
end
function M.AxisRotate(obj,axis)
    local drag=state(obj).drag
    if not drag or not drag.active then return end
    local center=Vector3.zero
    for _,p in drag.parts do center+=p.Position end
    center/=#drag.parts
    local rot=CFrame.new(center)*CFrame.fromAxisAngle(Vector3.FromAxis(axis or Enum.Axis.X),math.pi/2)*CFrame.new(-center)
    local frames={}
    for i,p in drag.parts do frames[i]=rot*p.CFrame end
    for i,p in drag.parts do p.CFrame=frames[i] end
    drag.anchor=rot:PointToWorldSpace(drag.anchor)
end
function M.MouseUp(obj)
    state(obj).drag=nil
end

-- Four pressure samples per face include both translation and rotational drag.
function M.EvaluateAsync(sensor,v,w,frame)
    local part=sensor.Parent
    assert(base(part),"FluidForceSensor must be attached to a BasePart")
    local size=part.Size
    local axes={frame.RightVector,frame.UpVector,-frame.LookVector}
    local lengths={size.X,size.Y,size.Z}
    local total,torque,weighted,mass=Vector3.zero,Vector3.zero,Vector3.zero,0
    local wind=workspace.GlobalWind or Vector3.zero
    local rho=workspace.AirDensity or 0.001225
    for i=1,3 do
        local j,k=i%3+1,(i+1)%3+1
        local area=lengths[j]*lengths[k]/4
        for side=-1,1,2 do
            local normal=axes[i]*side
            for a=-1,1,2 do
                for b=-1,1,2 do
                    local arm=normal*lengths[i]*0.5+axes[j]*lengths[j]*a*0.25+axes[k]*lengths[k]*b*0.25
                    local speed=math.max(0,(v-wind+w:Cross(arm)):Dot(normal))
                    local amount=0.5*rho*area*speed*speed
                    local force=normal*(-amount)
                    total+=force
                    torque+=arm:Cross(force)
                    weighted+=arm*amount
                    mass+=amount
                end
            end
        end
    end
    return total,torque,mass>0 and weighted/mass or Vector3.zero
end

local function matches(saved,generator,size,attrs)
    if not saved or saved.generator~=generator or saved.size~=size then return false end
    for k,v in attrs do if saved.attrs[k]~=v then return false end end
    for k,v in saved.attrs do if attrs[k]~=v then return false end end
    return true
end

-- Build detached; a failed or superseded generation never replaces a good one.
local function generate(model,force)
    assert(typeof(model)=="Instance" and model:IsA("ProceduralModel"),"Expected ProceduralModel")
    if not force then assert(model:IsDescendantOf(game),"ProceduralModel must be in the DataModel") end
    local cache=state(model)
    while cache.generating do
        assert(not force and coroutine.running()~=cache.generating,"Cannot force generation within OnGenerate")
        task.wait()
        if not model:IsDescendantOf(game) then return false end
    end
    local generator,size,attrs=model.Generator,model.Size,model:GetAttributes()
    if generator and matches(cache.generated,generator,size,attrs) and cache.generated.folder.Parent==model then return true end
    if not generator then
        -- The last successful contents remain editable after detaching a module.
        if cache.generated then cache.generated.generator=nil end
        set(model,"GenerationError","")
        return true
    end
    if not model:IsDescendantOf(game) then return false end
    local folder=Instance.new("GeneratedFolder")
    local pending={generator=generator,size=size,attrs=attrs,folder=folder}
    cache.generating=coroutine.running()
    local ok,err=pcall(function()
        local module=require(generator)
        assert(type(module)=="table" and type(module.OnGenerate)=="function","Generator must define OnGenerate")
        assert(model.Generator==generator,"Generator was replaced")
        for k,v in module.Attributes or {} do
            if model:GetAttribute(k)==nil then
                model:SetAttribute(k,v)
                attrs[k]=model:GetAttribute(k)
            end
        end
        local values=table.clone(attrs)
        local start=os.clock()
        local params={Size=size,Attributes=values,Pause=function()
            if not force and os.clock()-start>=0.002 then
                task.wait()
                start=os.clock()
            end
        end}
        module.OnGenerate(params,folder)
        assert(folder.Parent==nil,"Generator cannot reparent targetContainer")
    end)
    cache.generating=nil
    if cache.dirty then
        cache.dirty=nil
        if cache.changed then cache.changed() end
    end
    if not ok or not model:IsDescendantOf(game) or not matches(pending,model.Generator,model.Size,model:GetAttributes()) then
        folder:Destroy()
        if not ok and model:IsDescendantOf(game) then set(model,"GenerationError",string.sub(tostring(err),1,2048)) end
        return false
    end
    local old=cache.generated and cache.generated.folder
    cache.generated=pending
    folder.Parent=model
    local primary=state(folder).primary
    if primary and primary:IsDescendantOf(folder) then model.PrimaryPart=primary
    elseif old and model.PrimaryPart and model.PrimaryPart:IsDescendantOf(old) then model.PrimaryPart=nil end
    if old and old.Parent==model then old:Destroy() end
    set(model,"GenerationError","")
    return true
end
function M.observe(model)
    local cache=state(model)
    if not cache.changed then
        local function schedule()
            if cache.queued or not model.Parent or not model:IsDescendantOf(game) then return end
            local g=model.Generator
            if not g or not owned(g) or not g:IsA("ModuleScript") then return end
            cache.queued=true
            task.defer(function()
                cache.queued=nil
                if not model.Parent or not model:IsDescendantOf(game) then return end
                local current=model.Generator
                if not current or not owned(current) then return end
                if cache.generating then cache.dirty=true;return end
                generate(model,false)
            end)
        end
        cache.changed=schedule
        model:GetPropertyChangedSignal("Size"):Connect(schedule)
        model.AttributeChanged:Connect(schedule)
        model.AncestryChanged:Connect(schedule)
    end
    if not model.Generator then
        if cache.generated then cache.generated.generator=nil end
        set(model,"GenerationError","")
    else cache.changed() end
end
function M.ForceGeneration(model)
    local ok=generate(model,true)
    if not ok and state(model).changed then state(model).changed() end
    return ok
end
function M.WaitForGenerationAsync(model) return generate(model,false) end
return M
