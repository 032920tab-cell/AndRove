local _,set,_,internal,object,_,_,_,_,_,_,check = ...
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
function M.CreateTable(_,schema,raw,offset,scale,columns)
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
    data.raw=slice(raw,0,size)
    data.offset=slice(offset,0,stride)
    data.scale=slice(scale,0,stride)
    data.stride=stride
    data.count=count
    local t=Instance.new("FeatureMatchingTable")
    set(t,"SchemaName",schema.Name)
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

function M.Load(_,t)
    assert(typeof(t)=="Instance" and t:IsA("FeatureMatchingTable"),"Expected FeatureMatchingTable")
    local data=assert(internal(t).features,"No local feature data")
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
return M
