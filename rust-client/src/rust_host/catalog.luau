-- Catalog responses are session data. Do not infer private inventory or
-- ownership from public item records.
local _,_,_,_,_,read,_,pageObject=...
local M={}
local function positive(n)
    assert(type(n)=="number" and n>0 and n<2^53 and n%1==0,"Expected a positive id")
    return n
end
local function copy(value)
    if type(value)~="table" then return value end
    local out={}
    for k,v in value do out[k]=copy(v) end
    return out
end
local function pages(name,items,limit)
    limit=limit or 50
    assert(limit%1==0 and limit>=1 and limit<=100,"Invalid page size")
    local page={Name=name,ClassName=name,IsFinished=#items<=limit}
    local index,result=1
    function page.IsA(self,class)
        assert(self==result,"Invalid receiver")
        return class==name or class=="Pages" or class=="Instance" or class=="Object"
    end
    function page.GetCurrentPage(self,...)
        assert(self==result and select("#",...)==0,"Invalid page arguments")
        local out={}
        for i=index,math.min(index+limit-1,#items) do table.insert(out,copy(items[i])) end
        return out
    end
    function page.AdvanceToNextPageAsync(self,...)
        assert(self==result and select("#",...)==0,"Invalid page arguments")
        if not page.IsFinished then
            index+=limit
            page.IsFinished=index+limit>#items
        end
    end
    result=pageObject(page)
    return result
end
local function inventory()
    assert(read("inventoryAccess")==true,"Inventory read access has not been granted")
end
local function item(id,kind)
    assert(kind==Enum.AvatarItemType.Asset or kind==Enum.AvatarItemType.Bundle,"Invalid AvatarItemType")
    return read(if kind==Enum.AvatarItemType.Bundle then "bundles" else "items",positive(id))
end
local function required(row)
    assert(row~=nil,"Item not available in this session")
    return row
end
local function matches(value,kind)
    return value==kind or value==kind.Name or value==kind.Value
end
function M.GetAnimationsAsync(_,user)
    local id=if typeof(user)=="User" then user.UserId else user
    return pages("InventoryPages",read("animations",positive(id)) or {})
end
function M.GetAlliesAsync(_,id) return pages("StandardPages",read("allies",positive(id)) or {}) end
function M.GetEnemiesAsync(_,id) return pages("StandardPages",read("enemies",positive(id)) or {}) end
function M.GetBundleDetailsAsync(_,id) return required(read("bundles",positive(id))) end
function M.GetAssetIdsForPackageAsync(_,id) return required(read("packages",positive(id))) end
function M.GetItemDetailsAsync(_,id,kind) return required(item(id,kind)) end
function M.GetOutfitDetailsAsync(_,id) return required(read("outfitDetails",positive(id))) end
function M.GetBatchItemDetailsAsync(_,ids,kind)
    assert(#ids>0 and #ids<=100,"Invalid number of items")
    local result={}
    for _,id in ipairs(ids) do
        local entry=item(id,kind)
        if entry then table.insert(result,entry) end
    end
    return result
end
function M.GetBundlesByAssetIdAsync(_,id,limit)
    local rows={}
    for _,ref in read("bundlesByAsset",positive(id)) or {} do
        local row=if type(ref)=="table" then ref else read("bundles",ref)
        if row then table.insert(rows,row) end
    end
    return pages("CatalogPages",rows,limit or 10)
end
function M.GetFavoriteAsync(_,id,kind)
    inventory()
    return read("favorites",kind.Name,positive(id))==true
end
function M.GetHeadShapesAsync() return read("headShapes") or {} end
function M.GetInventoryAsync(_,types)
    inventory()
    local select={}
    for _,t in ipairs(types) do
        assert(typeof(t)=="EnumItem" and t.EnumType==Enum.AvatarAssetType,"Invalid AvatarAssetType")
        select[t.Name],select[t.Value]=true,true
    end
    local rows={}
    for _,row in read("inventory") or {} do
        local kind=row.AssetType or row.AssetTypeId
        if not next(select) or select[kind] or (typeof(kind)=="EnumItem" and select[kind.Name]) then
            table.insert(rows,row)
        end
    end
    return pages("InventoryPages",rows)
end
function M.GetOutfitsAsync(_,source,kind)
    inventory()
    local rows={}
    for _,row in read("outfits") or {} do
        if (not source or source==Enum.OutfitSource.All or matches(row.OutfitSource or row.Source,source))
        and (not kind or kind==Enum.OutfitType.All or matches(row.OutfitType or row.Type,kind)) then
            table.insert(rows,row)
        end
    end
    return pages("OutfitPages",rows)
end
function M.GetRecommendedAssetsAsync(_,kind,context)
    context=context or 0
    if context~=0 then positive(context) end
    return read("recommendedAssets",kind.Name,context) or read("recommendedAssets",kind.Name,0) or {}
end
function M.GetRecommendedBundlesAsync(_,id) return read("recommendedBundles",positive(id)) or {} end
function M.CreateHumanoidModelFromUserIdAsync(players,id)
    assert(typeof(players)=="Instance" and players:IsA("Players"),"Expected Players")
    if typeof(id)=="User" then id=id.UserId end
    local appearance=players:GetCharacterAppearanceInfoAsync(positive(id))
    local d=players:GetHumanoidDescriptionFromUserIdAsync(id)
    local rig=if appearance.playerAvatarType=="R6" then Enum.HumanoidRigType.R6 else Enum.HumanoidRigType.R15
    local ok,model=pcall(players.CreateHumanoidModelFromDescriptionAsync,players,d,rig)
    d:Destroy()
    if not ok then error(model,2) end
    return model
end

local function contains(text,needle)
    return needle=="" or (text and string.find(string.lower(text),string.lower(needle),1,true)~=nil)
end
local function free(kind,term,page)
    assert(page>=0 and page%1==0,"Invalid page")
    local start,found,out=page*20+1,0,{}
    for _,row in read(kind) or {} do
        if contains(row.Name or row.AssetName,term) then
            found+=1
            if found>=start then table.insert(out,row) end
            if #out==21 then break end
        end
    end
    return {{CurrentStartIndex=start,TotalCount=21,Results=out}}
end
function M.GetFreeModelsAsync(_,term,page) return free("freeModels",term,page) end
function M.GetFreeDecalsAsync(_,term,page) return free("freeDecals",term,page) end
local function duration(row) return row.DurationInSeconds or row.Duration or 0 end
function M.GetAudioMetadataAsync(_,ids)
    assert(#ids<=100,"Too many audio IDs")
    local rows={}
    for _,value in ipairs(ids) do
        local id=if type(value)=="string" then tonumber(value:match("^rbxassetid://(%d+)$") or value) else value
        local row=read("audioMetadata",positive(id))
        if row then table.insert(rows,row) end
    end
    return rows
end
function M.SearchAudioAsync(_,p)
    assert(typeof(p)=="Instance" and p:IsA("AudioSearchParams"),"Expected AudioSearchParams")
    assert(p.MinDuration>=0 and p.MaxDuration>=p.MinDuration,"Invalid duration range")
    local rows={}
    for _,row in read("audioCatalog") or {} do
        local seconds=duration(row)
        local artist,name=row.Artist or "",row.Title or row.Name or ""
        local tags=if type(row.Tags)=="table" then table.concat(row.Tags," ") else row.Tags or ""
        if seconds>=p.MinDuration and seconds<=p.MaxDuration
            and (not row.AudioSubType or matches(row.AudioSubType,p.AudioSubType))
            and contains(name,p.Title) and contains(artist,p.Artist)
            and contains(row.Album,p.Album) and contains(tags,p.Tag)
            and contains(name.." "..artist.." "..tags,p.SearchKeyword) then
            for k,v in row do if v=="" then row[k]=nil end end
            table.insert(rows,row)
        end
    end
    local order=p.SortType.Name
    if order=="ShortestToLongest" then table.sort(rows,function(a,b) return duration(a)<duration(b) end)
    elseif order=="LongestToShortest" then table.sort(rows,function(a,b) return duration(a)>duration(b) end)
    elseif order~="Relevance" then
        local key=({RecentlyCreated="Created",MostUsed="Uses",Trending="TrendScore"})[order]
        if key then table.sort(rows,function(a,b) return (a[key] or 0)>(b[key] or 0) end) end
    end
    return pages("AudioPages",rows,if p.MaxPageSize==0 then 50 else p.MaxPageSize)
end
return M
