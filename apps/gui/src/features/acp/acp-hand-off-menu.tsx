import { ArrowLeftRight } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { AcpAgentIcon } from "./acp-agent-icon";
import type { HarnessConfig } from "./acp-types";

/** Where a hand-off through a message ends: at a finished response, whose
 *  event seq or turn id the backend copies the transcript through. */
export type HandOffPoint = { through_seq: number } | { through_turn_id: string };

/** Same hit area and look as the copy / branch / fork buttons beside it. */
const ACTION =
  "flex min-h-8 min-w-8 items-center justify-center rounded px-1.5 py-1 text-muted-foreground hover:text-foreground";

/**
 * The per-message "hand off" control: pick another harness, and a new chat
 * starts on it with the conversation through this message as context.
 */
export function AcpHandOffMenu({
  sessionId,
  point,
  harnesses,
  currentHarnessId,
  onHandedOff,
}: {
  sessionId: string;
  point: HandOffPoint;
  /** Harnesses the conversation can be handed to (every other enabled one). */
  harnesses: readonly HarnessConfig[];
  currentHarnessId: string;
  /** Receives the new chat, already opened by the owner. */
  onHandedOff: (harnessId: string, point: HandOffPoint) => void | Promise<void>;
}) {
  const { t } = useTranslation("acp");
  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        render={
          <Button
            size="icon-xs"
            variant="ghost"
            className={ACTION}
            aria-label={t("session.handOffFromHere")}
            title={t("session.handOffFromHereTitle")}
            data-acp-hand-off={sessionId}
          />
        }
      >
        <ArrowLeftRight className="size-3.5" />
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="w-64 p-0" data-acp-handoff-menu="">
        <DropdownMenuGroup>
          <DropdownMenuLabel className="px-2 py-1.5">{t("session.handoffPick")}</DropdownMenuLabel>
          {harnesses
          .filter((harness) => harness.enabled && harness.id !== currentHarnessId)
            .map((harness) => (
              <DropdownMenuItem
              key={harness.id}
              data-acp-handoff-to={harness.id}
              onClick={() => void onHandedOff(harness.id, point)}
              className="py-1.5"
            >
              <AcpAgentIcon
                preset={harness.preset}
                name={harness.name}
                variant="inline"
                size={14}
                custom={!harness.preset}
              />
              <span className="min-w-0 flex-1 truncate">{harness.name}</span>
              </DropdownMenuItem>
            ))}
        </DropdownMenuGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
