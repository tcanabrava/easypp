-- Flex and Bison grammars inside a library or program folder.

-- A C parser or reentrant C scanner can be compiled as C++ without changing
-- its generated interface.
local function has_c_interface(file, bison)
  for line in file.read():gmatch("[^\n]+") do
    if line:match("^%s*%%%%") then return false end -- the rules start here
    if bison then
      if line:match('^%s*%%language%s*"c"') then return true end
    else
      for option in (line:match("^%s*%%option(.*)") or ""):gmatch("%S+") do
        if option == "reentrant" or option == "bison-bridge" then return true end
      end
    end
  end
  return false
end

local function describe(bison, cpp)
  return function(file)
    local cpp_skeleton = cpp and not has_c_interface(file, bison)
    local base = "{stem}" .. (bison and ".tab" or ".lex")
    local outputs = { base .. (cpp and ".cpp" or ".c") }
    local command = { bison and "bison" or "flex", "-o", "{output1}" }
    if cpp_skeleton then
      table.insert(command, bison and "--language=c++" or "--c++")
    end
    if bison or not cpp_skeleton then
      table.insert(outputs, base .. (cpp and ".hpp" or ".h"))
      table.insert(command, (bison and "--defines" or "--header-file") .. "={output2}")
    end
    table.insert(command, "--")
    table.insert(command, "{input}")
    return {
      outputs = outputs,
      command = command,
      -- Bison decides which other headers it writes for a C++ parser.
      private = bison and cpp_skeleton and "{stem}.bison" or nil,
    }
  end
end

local c_flags = {
  "-std=gnu2x",
  "-Wno-unused-function",
  "-Wno-unused-but-set-variable",
  "-Wno-error",
}
local cpp_flags = { "-Wno-error" }

generator { name = "flex", files = "*.l", language = "c", flags = c_flags, describe = describe(false, false) }
generator { name = "bison", files = "*.y", language = "c", flags = c_flags, describe = describe(true, false) }
generator { name = "flex", files = { "*.ll", "*.lpp" }, language = "c++", flags = cpp_flags, describe = describe(false, true) }
generator { name = "bison", files = { "*.yy", "*.ypp" }, language = "c++", flags = cpp_flags, describe = describe(true, true) }
