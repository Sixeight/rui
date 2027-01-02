-- Rui native Rex Block plugin entry point.
-- Install with `rui rex-block install --wire` and reload Rex:
--   rex config reload

local M = {}

local FLAVOR = "com.sixeight.rui.review"
local TERMINAL = "com.superlogical.terminal"
local DEFAULT_BINARY = __RUI_DEFAULT_BINARY__

local function file_exists(path)
  if type(path) ~= "string" or path == "" then return false end
  local f = io.open(path, "r")
  if f then
    f:close()
    return true
  end
  return false
end

local function find_binary(explicit)
  if type(explicit) == "string" and explicit ~= "" then return explicit end
  if type(DEFAULT_BINARY) == "string" and file_exists(DEFAULT_BINARY) then
    return DEFAULT_BINARY
  end
  local home = os.getenv("HOME") or os.getenv("USERPROFILE") or ""
  local candidates = {
    home .. "/.cargo/bin/rui",
    home .. "/.local/bin/rui",
    "/usr/local/bin/rui",
    "/opt/homebrew/bin/rui",
  }
  for _, path in ipairs(candidates) do
    if file_exists(path) then return path end
  end
  return DEFAULT_BINARY or "rui"
end

local function current_pane_cwd(ctx)
  if not (ctx and ctx.block_id) then return nil end
  local ok, process = pcall(rex.block.call, TERMINAL, "process", { block_id = ctx.block_id })
  if not ok or type(process) ~= "table" then return nil end
  local fg = process.foreground and process.foreground.cwd
  if type(fg) == "string" and fg ~= "" then return fg end
  local child = process.child and process.child.cwd
  if type(child) == "string" and child ~= "" then return child end
  return nil
end

local function path_basename(path)
  if type(path) ~= "string" or path == "" then return nil end
  local trimmed = path:gsub("/+$", "")
  if trimmed == "" then return nil end
  return trimmed:match("([^/]+)$")
end

function M.open(ctx, args)
  args = args or {}
  local dir = args.dir
  if type(dir) ~= "string" or dir == "" then
    dir = current_pane_cwd(ctx)
  end

  local block_opts = {}
  if type(dir) == "string" and dir ~= "" then block_opts.dir = dir end
  if type(args.mode) == "string" and args.mode ~= "" then block_opts.mode = args.mode end
  if type(args.pr) == "number" then block_opts.pr = args.pr end

  local repo_name = path_basename(dir)
  local prefix = "rui"
  if args.mode == "prs" then
    prefix = "rui:prs"
  elseif args.mode == "local" then
    prefix = "rui:local"
  end
  local label = repo_name and (prefix .. " · " .. repo_name) or prefix
  local window_label = repo_name and ("Rui · " .. repo_name) or "Rui"

  local layout = {
    block = {
      flavor = FLAVOR,
      label = label,
      options = block_opts,
    },
  }

  local in_tab = args.placement == "tab" or not (ctx and ctx.block_id)
  local result, err
  if in_tab then
    local req = {
      layout = layout,
      window_label = window_label,
    }
    if ctx and ctx.session_id then req.session_id = ctx.session_id end
    result, err = rex.session.new_window(req)
  else
    local req = {
      anchor_id = ctx.block_id,
      direction = "horizontal",
      side = "after",
      ratio = 0.55,
      focus = true,
      layout = layout,
    }
    if ctx and ctx.session_id then req.session_id = ctx.session_id end
    result, err = rex.session.new_split(req)
  end

  if not result then
    error("rui: " .. tostring(err), 0)
  end
  return { block_id = result.block_ids and result.block_ids[1] }
end

function M.setup(options)
  options = options or {}
  if not rex.plugin then
    rex.log("warn", "rui: requires Rex server 1.1 or later")
    return M
  end

  local binary = find_binary(options.binary)

  rex.plugin{
    name = "rui",
    command = { binary, "rex-plugin" },
  }

  rex.action{
    name = "rui_open",
    title = "Rui: Open Review",
    category = "Review",
    keywords = "rui pr diff github code review",
    description = "Open the full Rui review block for the current repository.",
    args = {
      dir = "string?",
      mode = "string?",
      pr = "integer?",
      placement = "string?",
    },
    run = M.open,
  }

  rex.action{
    name = "rui_open_local",
    title = "Rui: Local Diff",
    category = "Review",
    keywords = "rui local diff git changes review",
    description = "Open the Rui block in local git diff mode beside the focused pane.",
    args = {
      dir = "string?",
      placement = "string?",
    },
    run = function(ctx, args)
      args = args or {}
      return M.open(ctx, { dir = args.dir, mode = "local", placement = args.placement })
    end,
  }

  rex.action{
    name = "rui_open_prs",
    title = "Rui: Pull Requests",
    category = "Review",
    keywords = "rui pr pull request github review list",
    description = "Open the Rui block in GitHub pull request list mode.",
    args = {
      dir = "string?",
      placement = "string?",
    },
    run = function(ctx, args)
      args = args or {}
      return M.open(ctx, { dir = args.dir, mode = "prs", placement = args.placement })
    end,
  }

  return M
end

return M
