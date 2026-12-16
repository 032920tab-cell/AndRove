local _,set,_,internal,object,readHost,_,_,_,_,_,check = ...
local M = {}
local maxBytes = 64*1024*1024

local function slice(b,start,size)
    local out=buffer.create(size)
    buffer.copy(out,0,b,start,size)
    return out
end

local function snapshot(source)
    local entries,bytes=0,0
    local function copy(v,depth)
        if type(v)=="buffer" then
            bytes+=buffer.len(v)
            assert(bytes<=maxBytes,"Feature data too large")
            return slice(v,0,buffer.len(v))
        end
        if type(v)~="table" then
            assert(type(v)=="number" or type(v)=="string" or type(v)=="boolean","Invalid feature value")
            return v
        end
        assert(depth<32,"Recursive or deeply nested feature data")
        local out={}
        for k,item in next,v do
            entries+=1
            assert(entries<=1000000,"Too many feature values")
            assert(type(k)=="string" or type(k)=="number","Invalid feature key")
            out[k]=copy(item,depth+1)
        end
        return out
    end
    return copy(source,0)
end

local function length(a)
    assert(type(a)=="table","Expected array")
    local n=0
    for k in next,a do
        assert(type(k)=="number" and k>=1 and k%1==0,"Invalid array key")
        n+=1
    end
    assert(rawlen(a)==n,"Sparse array")
    return n
end

-- Local authoring layout: contiguous float32 rows, one offset and scale per dimension.
local function featureData(schema,raw,offset,scale,columns,hostOwned)
    local data=snapshot({schema=schema,columns=columns or {}})
    schema=data.schema
    assert(type(schema.Name)=="string" and length(schema.Channels)>0,"Invalid feature schema")
    if schema.TagColumns then length(schema.TagColumns) end
    local dims=0
    for _,channel in schema.Channels do
        local n=channel.Dimensions
        assert(type(n)=="number" and n>0 and n%1==0,"Invalid channel dimensions")
        dims+=n
    end
    local stride=dims*4
    assert(buffer.len(offset)==stride and buffer.len(scale)==stride,"Invalid feature transform")
    local size=buffer.len(raw)
    assert(size%stride==0 and size+2*stride<=maxBytes,"Invalid feature buffer size")
    local count=size/stride
    for key,values in data.columns do
        assert(type(key)=="string" and length(values)==count,"Invalid metadata column")
    end
    -- Host decoding already allocated private buffers for this call.
    data.raw=hostOwned and raw or slice(raw,0,size)
    data.offset=hostOwned and offset or slice(offset,0,stride)
    data.scale=hostOwned and scale or slice(scale,0,stride)
    data.stride=stride
    data.count=count
    return data
end

function M.CreateTable(_,schema,raw,offset,scale,columns)
    local data=featureData(schema,raw,offset,scale,columns,false)
    local t=Instance.new("FeatureMatchingTable")
    set(t,"SchemaName",data.schema.Name)
    internal(t).features=data
    return t
end

function M.GetSchema(o)
    local data=internal(o).features
    if data then return snapshot(data.schema) end
    local out={Name=o.SchemaName,Fields={}}
    for _,item in o:GetChildren() do
        if item:IsA("ValueBase") then out.Fields[item.Name]=typeof(item.Value) end
    end
    return out
end

local function finite(x)
    assert(type(x)=="number" and math.abs(x)<math.huge,"Expected finite feature value")
    return x
end

-- Local layout convention: raw query and stored rows use the same units.
-- Standardize deltas by the per-dimension scale before scoring.
local function standardize(data,query,validateOnly,transform)
    transform=transform or data
    assert(buffer.len(query)==data.stride,"Invalid query dimensions")
    local result=not validateOnly and buffer.create(data.stride)
    for i=0,data.stride-4,4 do
        local value=buffer.readf32(query,i)-buffer.readf32(transform.offset,i)
        local scale=finite(buffer.readf32(transform.scale,i))
        local normalized=finite(value/scale)
        if result then
            buffer.writef32(result,i,normalized)
            finite(buffer.readf32(result,i))
        end
    end
    return result
end

local function before(a,b)
    return a.rank<b.rank or (a.rank==b.rank and a.Row<b.Row)
end

-- Max heap: reuse the worst entry when a better match displaces it.
local function offer(heap,limit,row,rank,cost)
    local n=#heap
    if n==limit then
        local hit=heap[1]
        if rank>hit.rank or (rank==hit.rank and row>=hit.Row) then return end
        hit.rank,hit.Row,hit.cost=rank,row,cost
        local i=1
        while 2*i<=n do
            local j=i*2
            if j<n and before(heap[j],heap[j+1]) then j+=1 end
            if not before(hit,heap[j]) then break end
            heap[i]=heap[j]
            i=j
        end
        heap[i]=hit
    else
        local hit={Row=row,rank=rank,cost=cost}
        local i=n+1
        while i>1 do
            local parent=math.floor(i/2)
            if not before(heap[parent],hit) then break end
            heap[i]=heap[parent]
            i=parent
        end
        heap[i]=hit
    end
end

local function prepare(data,p)
    assert(typeof(p)=="Object" and p.ClassName=="FeatureSearchParams","Expected FeatureSearchParams")
    assert(p.MaxResults>0 and p.MaxDistance>=0 and p.AnchorCostScale>=0,"Invalid search limits")
    local key=p.NormalizationKey
    local transform=if key==0 then data else data.transforms and data.transforms[key]
    assert(transform,"Unknown feature normalization key")
    local weights=p:GetChannelWeights()
    local channels={}
    local start=0
    for i,c in data.schema.Channels do
        local weight=weights[c.Name] or 1
        assert(weight>=0,"Invalid channel weight")
        local stop=start+4*c.Dimensions
        channels[i]={name=c.Name,start=start,stop=stop,weight=weight}
        start=stop
    end
    local filters={}
    for key,values in p:GetFilters() do
        local allowed={}
        if type(values)=="table" then
            for _,v in values do allowed[v]=true end
        else
            allowed[values]=true
        end
        table.insert(filters,{column=assert(data.columns[key],"Unknown filter column"),allowed=allowed})
    end
    local biases=p:GetCostBiases()
    for _,bias in biases do
        assert(type(bias)=="table" and type(bias.Tag)=="string","Expected tag cost bias")
        finite(bias.Bias)
    end
    local random=p.SelectionMode==Enum.FeatureSelectionMode.WeightedRandom
    assert(not random or p.SelectionTemperature>0,"Invalid selection temperature")
    return {transform=transform,channels=channels,filters=filters,biases=biases,fields=p:GetReturnedFields(),
        costs=p.ReturnChannelCosts,limit=p.MaxResults,maxCost=p.MaxDistance^2,
        anchor=p.AnchorRow,ignore=p.AnchorIgnoresTagFilters,scale=p.AnchorCostScale,
        random=random,seed=p.SelectionSeed,temp=p.SelectionTemperature}
end

local function search(data,query,plan)
    standardize(data,query,true,plan.transform)
    local scale=plan.transform.scale
    local rng=plan.random and Random.new(plan.seed)
    local hits={}
    local function distance(row,parts)
        local total=0
        local base=row*data.stride
        for _,c in plan.channels do
            local sum=0
            for i=c.start,c.stop-4,4 do
                -- The offset cancels. Subtract before scaling so identical
                -- inputs stay exact even when the quotient rounds in float32.
                local x=buffer.readf32(data.raw,base+i)-buffer.readf32(query,i)
                local delta=x/buffer.readf32(scale,i)
                sum+=delta*delta
            end
            sum*=c.weight
            if parts then parts[c.name]=sum end
            total+=sum
        end
        return finite(total)
    end
    for row=0,data.count-1 do
        local anchor=row==plan.anchor
        local accept=true
        if not (anchor and plan.ignore) then
            for _,f in plan.filters do
                if not f.allowed[f.column[row+1]] then accept=false break end
            end
        end
        if not accept then continue end
        local cost=distance(row)
        if cost>plan.maxCost then continue end
        local rank=anchor and cost*plan.scale or cost
        for _,bias in plan.biases do
            for _,name in data.schema.TagColumns or {} do
                local column=data.columns[name]
                if column and column[row+1]==bias.Tag then rank+=bias.Bias break end
            end
        end
        if rng then
            local u=math.clamp(rng:NextNumber(),1e-15,1-1e-15)
            rank+=plan.temp*math.log(-math.log(u))
        end
        offer(hits,plan.limit,row,finite(rank),cost)
    end
    table.sort(hits,before)
    for _,hit in hits do
        hit.Distance=math.sqrt(hit.cost)
        hit.cost,hit.rank=nil,nil
        if plan.costs then
            hit.ChannelCosts={}
            distance(hit.Row,hit.ChannelCosts)
        end
        local fields={}
        for _,key in plan.fields do
            local column=data.columns[key]
            if column then fields[key]=column[hit.Row+1] end
        end
        hit.Metadata=snapshot(fields)
    end
    return {Results=hits}
end

local function makeSession(svc,data)
    local methods={ClassName="FeatureMatchingSession"}
    local session
    function methods:IsA(class)
        assert(self==session and type(class)=="string","Expected session and class name")
        return class=="Object" or class=="FeatureMatchingSession"
    end
    local function bind(name,f)
        methods[name]=function(self,...)
            assert(self==session,"Expected FeatureMatchingSession")
            check(name)
            return f(...)
        end
    end
    local function validate(row)
        assert(type(row)=="number" and row%1==0 and row>=0 and row<data.count,"Row out of range")
    end
    local function read(row)
        validate(row)
        return slice(data.raw,row*data.stride,data.stride)
    end
    bind("GetSchemaName",function() return data.schema.Name end)
    bind("GetChannels",function() return snapshot(data.schema.Channels) end)
    bind("GetTagColumns",function() return snapshot(data.schema.TagColumns or {}) end)
    bind("GetDimensionCount",function() return data.stride/4 end)
    bind("GetRowCount",function() return data.count end)
    bind("GetFeatureRow",read)
    bind("StandardizeQuery",function(query) return standardize(data,query) end)
    local function plan(p)
        if p==nil then p=svc:CreateSearchParams() end
        return prepare(data,p)
    end
    bind("Search",function(query,p)
        return search(data,query,plan(p))
    end)
    bind("SearchBatch",function(queries,shared,individual)
        local n=length(queries)
        local count=if individual==nil then 0 else length(individual)
        assert(count==0 or count==n,"Expected one parameter set per query")
        local common=if count==0 then plan(shared) else nil
        local results=table.create(n)
        for i=1,n do
            results[i]=search(data,rawget(queries,i),common or plan(rawget(individual,i)))
        end
        return results
    end)
    bind("GetFeatureRows",function(rows)
        local n=length(rows)
        assert(n<=1000000 and n*data.stride<=maxBytes,"Too many feature rows")
        local out=table.create(n)
        for i=1,n do out[i]=read(rawget(rows,i)) end
        return out
    end)
    bind("GetMetadataRow",function(row)
        validate(row)
        local out={}
        for name,column in data.columns do out[name]=column[row+1] end
        return snapshot(out)
    end)
    session=object(methods)
    return session
end

local function authored(t)
    assert(typeof(t)=="Instance" and t:IsA("FeatureMatchingTable"),"Expected FeatureMatchingTable")
    return assert(internal(t).features,"No local feature data")
end

function M.Load(svc,t)
    return makeSession(svc,authored(t))
end

function M.LoadAsync(svc,source)
    assert(typeof(source)=="Content","Expected Content")
    local data,key
    if source.SourceType==Enum.ContentSourceType.Object then
        data=authored(source.Object)
    else
        local uri=source.Uri
        key=uri and #uri<=32 and string.match(uri,"^rbxassetid://([1-9]%d*)$")
        assert(key and tonumber(key)<2^53,"Expected feature table asset ID")
    end
    if task and coroutine.isyieldable() then task.wait() end
    if key then
        local asset=readHost("featureTables",key)
        assert(type(asset)=="table" and asset.AssetId==tonumber(key),"Feature table unavailable")
        data=featureData(asset.Schema,asset.RawFeatures,asset.Offset,asset.Scale,asset.MetadataColumns,true)
        if asset.Normalizations~=nil then
            assert(type(asset.Normalizations)=="table","Expected feature normalization map")
            local bytes=buffer.len(data.raw)+2*data.stride
            data.transforms={}
            for name,t in asset.Normalizations do
                local id=type(name)=="string" and #name<=17 and tonumber(name)
                assert(id and id~=0 and math.abs(id)<2^53 and string.format("%.0f",id)==name,
                    "Invalid feature normalization key")
                bytes+=2*data.stride
                assert(bytes<=maxBytes and type(t)=="table" and buffer.len(t.Offset)==data.stride
                    and buffer.len(t.Scale)==data.stride,"Invalid feature normalization buffers")
                for i=0,data.stride-4,4 do
                    finite(buffer.readf32(t.Offset,i))
                    assert(finite(buffer.readf32(t.Scale,i))~=0,"Zero feature scale")
                end
                data.transforms[id]={offset=t.Offset,scale=t.Scale}
            end
        end
    end
    return makeSession(svc,data)
end
return M
