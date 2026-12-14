import * as React from "react"
import { Command as CommandPrimitive } from "cmdk"
import { cn } from "cn"

import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import {
  InputGroup,
  InputGroupAddon,
} from "@/components/ui/input-group"
import { SearchIcon, CheckIcon } from "lucide-react"

function Command({
  className,
  ...props
}: React.ComponentProps<typeof CommandPrimitive>) {
  return (
    <CommandPrimitive
      data-slot="command"
      className={cn(
        "flex size-full flex-col overflow-hidden rounded-xl! bg-popover p-1 text-popover-foreground",
        className
      )}
      {...props}
    />
  )
}

function CommandDialog({
  title = "Command Palette",
  description = "Search for a command to run...",
  children,
  className,
  showCloseButton = false,
  ...props
}: Omit<React.ComponentProps<typeof Dialog>, "children"> & {
  title?: string
  description?: string
  className?: string
  showCloseButton?: boolean
  children: React.ReactNode
}) {
  return (
    <Dialog {...props}>
      <DialogHeader className="sr-only">
        <DialogTitle>{title}</DialogTitle>
        <DialogDescription>{description}</DialogDescription>
      </DialogHeader>
      <DialogContent
        className={cn(
          "top-1/3 translate-y-0 overflow-hidden rounded-xl! p-0",
          className
        )}
        showCloseButton={showCloseButton}
      >
        {children}
      </DialogContent>
    </Dialog>
  )
}

function CommandInput({
  className,
  variant = "boxed",
  wrapperClassName,
  leading,
  trailing,
  ...props
}: React.ComponentProps<typeof CommandPrimitive.Input> & {
  /** "boxed" (default): the popover-style field. "plain": borderless
   *  query row. "palette": Orca-style inset rounded search bar with
   *  leading scope chips and trailing filter controls. */
  variant?: "boxed" | "plain" | "palette"
  wrapperClassName?: string
  leading?: React.ReactNode
  trailing?: React.ReactNode
}) {
  if (variant === "palette") {
    return (
      <div
        data-slot="command-input-wrapper"
        data-cmdk-input-wrapper=""
        className={cn(
          "flex items-center rounded-lg border border-border/65 bg-muted/35 px-3 py-1 shadow-[inset_0_1px_0_rgba(255,255,255,0.04)]",
          wrapperClassName
        )}
      >
        <SearchIcon className="mr-2.5 size-4 shrink-0 text-muted-foreground/65" aria-hidden="true" />
        {leading}
        <CommandPrimitive.Input
          data-slot="command-input"
          className={cn(
            "flex h-11 min-w-0 flex-1 rounded-md bg-transparent py-2 text-sm text-ellipsis outline-hidden placeholder:text-muted-foreground placeholder:text-ellipsis disabled:cursor-not-allowed disabled:opacity-50",
            className
          )}
          {...props}
        />
        {trailing}
      </div>
    )
  }
  if (variant === "plain") {
    return (
      <div data-slot="command-input-wrapper" className={cn("border-b px-4 py-3", wrapperClassName)}>
        <CommandPrimitive.Input
          data-slot="command-input"
          className={cn(
            "w-full bg-transparent pr-7 text-sm outline-hidden placeholder:text-muted-foreground disabled:cursor-not-allowed disabled:opacity-50",
            className
          )}
          {...props}
        />
      </div>
    )
  }
  return (
    <div data-slot="command-input-wrapper" className={cn("p-1 pb-0", wrapperClassName)}>
      <InputGroup className="h-8! rounded-lg! border-input/30 bg-input/30 shadow-none! *:data-[slot=input-group-addon]:pl-2!">
        <CommandPrimitive.Input
          data-slot="command-input"
          className={cn(
            "w-full text-sm outline-hidden disabled:cursor-not-allowed disabled:opacity-50",
            className
          )}
          {...props}
        />
        <InputGroupAddon>
          <SearchIcon className="size-4 shrink-0 opacity-50" />
        </InputGroupAddon>
      </InputGroup>
    </div>
  )
}

function CommandList({
  className,
  variant = "default",
  animateHeight = false,
  ...props
}: React.ComponentProps<typeof CommandPrimitive.List> & {
  variant?: "default" | "palette"
  animateHeight?: boolean
}) {
  return (
    <CommandPrimitive.List
      data-slot="command-list"
      className={cn(
        variant === "palette"
          ? "max-h-[min(540px,calc(100vh-14rem))] overflow-x-hidden overflow-y-auto px-2.5 pt-2 pb-2.5 scroll-pt-2 scroll-pb-2.5 [scrollbar-gutter:stable] outline-none [&_[cmdk-list-sizer]]:flow-root"
          : "no-scrollbar max-h-72 scroll-py-1 overflow-x-hidden overflow-y-auto outline-none",
        animateHeight &&
          "h-[min(calc(var(--cmdk-list-height,320px)+18px),540px,calc(100vh-14rem))] transition-[height] duration-150 ease-out motion-reduce:transition-none",
        className
      )}
      {...props}
    />
  )
}

function CommandEmpty({
  className,
  ...props
}: React.ComponentProps<typeof CommandPrimitive.Empty>) {
  return (
    <CommandPrimitive.Empty
      data-slot="command-empty"
      className={cn("py-6 text-center text-sm", className)}
      {...props}
    />
  )
}

function CommandGroup({
  className,
  ...props
}: React.ComponentProps<typeof CommandPrimitive.Group>) {
  return (
    <CommandPrimitive.Group
      data-slot="command-group"
      className={cn(
        "overflow-hidden p-1 text-foreground **:[[cmdk-group-heading]]:px-2 **:[[cmdk-group-heading]]:py-1.5 **:[[cmdk-group-heading]]:text-xs **:[[cmdk-group-heading]]:font-medium **:[[cmdk-group-heading]]:text-muted-foreground",
        className
      )}
      {...props}
    />
  )
}

function CommandSeparator({
  className,
  ...props
}: React.ComponentProps<typeof CommandPrimitive.Separator>) {
  return (
    <CommandPrimitive.Separator
      data-slot="command-separator"
      className={cn("-mx-1 h-px bg-border", className)}
      {...props}
    />
  )
}

function CommandItem({
  className,
  children,
  shape = "default",
  ...props
}: React.ComponentProps<typeof CommandPrimitive.Item> & {
  /** "palette-row": Orca-style full-width rounded row without the trailing check column. */
  shape?: "default" | "palette-row"
}) {
  return (
    <CommandPrimitive.Item
      data-slot="command-item"
      className={cn(
        shape === "palette-row"
          ? "group/command-item relative mx-0.5 flex cursor-pointer items-center gap-3 rounded-lg border border-transparent px-3 py-2 text-left text-sm outline-hidden select-none transition-[background-color,border-color,box-shadow] data-[disabled=true]:pointer-events-none data-[disabled=true]:opacity-50 data-[selected=true]:border-border data-[selected=true]:bg-accent data-[selected=true]:text-foreground [&_svg]:pointer-events-none [&_svg]:shrink-0"
          : "group/command-item relative flex cursor-default items-center gap-2 rounded-sm px-2 py-1.5 text-sm outline-hidden select-none in-data-[slot=dialog-content]:rounded-lg! data-[disabled=true]:pointer-events-none data-[disabled=true]:opacity-50 data-selected:bg-muted data-selected:text-foreground [&_svg]:pointer-events-none [&_svg]:shrink-0 [&_svg:not([class*='size-'])]:size-4 data-selected:*:[svg]:text-foreground",
        className
      )}
      {...props}
    >
      {children}
      {shape !== "palette-row" && (
        <CheckIcon className="ml-auto opacity-0 group-has-data-[slot=command-shortcut]/command-item:hidden group-data-[checked=true]/command-item:opacity-100" />
      )}
    </CommandPrimitive.Item>
  )
}

function CommandShortcut({
  className,
  ...props
}: React.ComponentProps<"span">) {
  return (
    <span
      data-slot="command-shortcut"
      className={cn(
        "ml-auto text-xs tracking-widest text-muted-foreground group-data-selected/command-item:text-foreground",
        className
      )}
      {...props}
    />
  )
}

export {
  Command,
  CommandDialog,
  CommandInput,
  CommandList,
  CommandEmpty,
  CommandGroup,
  CommandItem,
  CommandShortcut,
  CommandSeparator,
}
