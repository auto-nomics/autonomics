/**
 * Official brand icons for external ACP harnesses.
 *
 * SVG glyphs and bundled PNG icon assets mirror Orca (`stablyai/orca`, MIT;
 * see `./agent-icons/ORCA-LICENSE`) with additional official marks from the
 * Agent Client Protocol Registry (`junie`, `glm-acp-agent`).
 */
import { useId, type ReactNode } from "react";
import { Terminal } from "lucide-react";
import { cn } from "@/lib/utils";

import ampUrl from "./agent-icons/amp.png?inline";
import anteUrl from "./agent-icons/ante.png?inline";
import antigravityUrl from "./agent-icons/antigravity.png?inline";
import augUrl from "./agent-icons/aug.png?inline";
import autohandUrl from "./agent-icons/autohand.png?inline";
import clineUrl from "./agent-icons/cline.png?inline";
import codebuddyUrl from "./agent-icons/codebuddy.png?inline";
import codebuffUrl from "./agent-icons/codebuff.png?inline";
import commandCodeUrl from "./agent-icons/command-code.png?inline";
import continueUrl from "./agent-icons/continue.png?inline";
import crushUrl from "./agent-icons/crush.png?inline";
import cursorUrl from "./agent-icons/cursor.png?inline";
import devinUrl from "./agent-icons/devin.png?inline";
import dshUrl from "./agent-icons/dsh.png?inline";
import freebuffUrl from "./agent-icons/freebuff.png?inline";
import geminiUrl from "./agent-icons/gemini.png?inline";
import gooseUrl from "./agent-icons/goose.png?inline";
import hermesUrl from "./agent-icons/hermes.png?inline";
import jcodeUrl from "./agent-icons/jcode.png?inline";
import kimiUrl from "./agent-icons/kimi.png?inline";
import kiroUrl from "./agent-icons/kiro.png?inline";
import mimoCodeUrl from "./agent-icons/mimo-code.png?inline";
import minimaxCodeUrl from "./agent-icons/minimax-code.png?inline";
import mistralVibeUrl from "./agent-icons/mistral-vibe.png?inline";
import museUrl from "./agent-icons/muse.png?inline";
import openclaudeUrl from "./agent-icons/openclaude.png?inline";
import openclawUrl from "./agent-icons/openclaw.png?inline";
import primeAgentUrl from "./agent-icons/prime-agent.png?inline";
import qoderCnUrl from "./agent-icons/qoder-cn.png?inline";
import qoderUrl from "./agent-icons/qoder.png?inline";
import qwenCodeUrl from "./agent-icons/qwen-code.png?inline";
import reasonixUrl from "./agent-icons/reasonix.png?inline";
import rovoUrl from "./agent-icons/rovo.png?inline";
import traeUrl from "./agent-icons/trae.png?inline";
import zcodeUrl from "./agent-icons/zcode.png?inline";

function ClaudeIcon({ size }: { size: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden="true">
      <path
        d="M4.709 15.955l4.72-2.647.08-.23-.08-.128H9.2l-.79-.048-2.698-.073-2.339-.097-2.266-.122-.571-.121L0 11.784l.055-.352.48-.321.686.06 1.52.103 2.278.158 1.652.097 2.449.255h.389l.055-.157-.134-.098-.103-.097-2.358-1.596-2.552-1.688-1.336-.972-.724-.491-.364-.462-.158-1.008.656-.722.881.06.225.061.893.686 1.908 1.476 2.491 1.833.365.304.145-.103.019-.073-.164-.274-1.355-2.446-1.446-2.49-.644-1.032-.17-.619a2.97 2.97 0 01-.104-.729L6.283.134 6.696 0l.996.134.42.364.62 1.414 1.002 2.229 1.555 3.03.456.898.243.832.091.255h.158V9.01l.128-1.706.237-2.095.23-2.695.08-.76.376-.91.747-.492.584.28.48.685-.067.444-.286 1.851-.559 2.903-.364 1.942h.212l.243-.242.985-1.306 1.652-2.064.73-.82.85-.904.547-.431h1.033l.76 1.129-.34 1.166-1.064 1.347-.881 1.142-1.264 1.7-.79 1.36.073.11.188-.02 2.856-.606 1.543-.28 1.841-.315.833.388.091.395-.328.807-1.969.486-2.309.462-3.439.813-.042.03.049.061 1.549.146.662.036h1.622l3.02.225.79.522.474.638-.079.485-1.215.62-1.64-.389-3.829-.91-1.312-.329h-.182v.11l1.093 1.068 2.006 1.81 2.509 2.33.127.578-.322.455-.34-.049-2.205-1.657-.851-.747-1.926-1.62h-.128v.17l.444.649 2.345 3.521.122 1.08-.17.353-.608.213-.668-.122-1.374-1.925-1.415-2.167-1.143-1.943-.14.08-.674 7.254-.316.37-.729.28-.607-.461-.322-.747.322-1.476.389-1.924.315-1.53.286-1.9.17-.632-.012-.042-.14.018-1.434 1.967-2.18 2.945-1.726 1.845-.414.164-.717-.37.067-.662.401-.589 2.388-3.036 1.44-1.882.93-1.086-.006-.158h-.055L4.132 18.56l-1.13.146-.487-.456.061-.746.231-.243 1.908-1.312-.006.006z"
        fill="#D97757"
        fillRule="nonzero"
      />
    </svg>
  );
}

function OpenAIIcon({ size }: { size: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="currentColor" fillRule="evenodd" aria-hidden="true">
      <path d="M9.205 8.658v-2.26c0-.19.072-.333.238-.428l4.543-2.616c.619-.357 1.356-.523 2.117-.523 2.854 0 4.662 2.212 4.662 4.566 0 .167 0 .357-.024.547l-4.71-2.759a.797.797 0 00-.856 0l-5.97 3.473zm10.609 8.8V12.06c0-.333-.143-.57-.429-.737l-5.97-3.473 1.95-1.118a.433.433 0 01.476 0l4.543 2.617c1.309.76 2.189 2.378 2.189 3.948 0 1.808-1.07 3.473-2.76 4.163zM7.802 12.703l-1.95-1.142c-.167-.095-.239-.238-.239-.428V5.899c0-2.545 1.95-4.472 4.591-4.472 1 0 1.927.333 2.712.928L8.23 5.067c-.285.166-.428.404-.428.737v6.898zM12 15.128l-2.795-1.57v-3.33L12 8.658l2.795 1.57v3.33L12 15.128zm1.796 7.23c-1 0-1.927-.332-2.712-.927l4.686-2.712c.285-.166.428-.404.428-.737v-6.898l1.974 1.142c.167.095.238.238.238.428v5.233c0 2.545-1.974 4.472-4.614 4.472zm-5.637-5.303l-4.544-2.617c-1.308-.761-2.188-2.378-2.188-3.948A4.482 4.482 0 014.21 6.327v5.423c0 .333.143.571.428.738l5.947 3.449-1.95 1.118a.432.432 0 01-.476 0zm-.262 3.9c-2.688 0-4.662-2.021-4.662-4.519 0-.19.024-.38.047-.57l4.686 2.71c.286.167.571.167.856 0l5.97-3.448v2.26c0 .19-.07.333-.237.428l-4.543 2.616c-.619.357-1.356.523-2.117.523zm5.899 2.83a5.947 5.947 0 005.827-4.756C22.287 18.339 24 15.84 24 13.296c0-1.665-.713-3.282-1.998-4.448.119-.5.19-.999.19-1.498 0-3.401-2.759-5.947-5.946-5.947-.642 0-1.26.095-1.88.31A5.962 5.962 0 0010.205 0a5.947 5.947 0 00-5.827 4.757C1.713 5.447 0 7.945 0 10.49c0 1.666.713 3.283 1.998 4.448-.119.5-.19 1-.19 1.499 0 3.401 2.759 5.946 5.946 5.946.642 0 1.26-.095 1.88-.309a5.96 5.96 0 004.162 1.713z" />
    </svg>
  );
}

function OpenCodeIcon({ size }: { size: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 512 512" fill="none" aria-hidden="true">
      <path d="M320 224V352H192V224H320Z" fill="currentColor" fillOpacity="0.28" />
      <path
        fillRule="evenodd"
        clipRule="evenodd"
        d="M384 416H128V96H384V416ZM320 160H192V352H320V160Z"
        fill="currentColor"
      />
    </svg>
  );
}

function CopilotIcon({ size }: { size: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
      <path d="M7.998 15.035c-4.562 0-7.873-2.914-7.998-3.749V9.338c.085-.628.677-1.686 1.588-2.065.013-.07.024-.143.036-.218.029-.183.06-.384.126-.612-.201-.508-.254-1.084-.254-1.656 0-.87.128-1.769.693-2.484.579-.733 1.494-1.124 2.724-1.261 1.206-.134 2.262.034 2.944.765.05.053.096.108.139.165.044-.057.094-.112.143-.165.682-.731 1.738-.899 2.944-.765 1.23.137 2.145.528 2.724 1.261.566.715.693 1.614.693 2.484 0 .572-.053 1.148-.254 1.656.066.228.098.429.126.612.012.076.024.148.037.218.924.385 1.522 1.471 1.591 2.095v1.872c0 .766-3.351 3.795-8.002 3.795Zm0-1.485c2.28 0 4.584-1.11 5.002-1.433V7.862l-.023-.116c-.49.21-1.075.291-1.727.291-1.146 0-2.059-.327-2.71-.991A3.222 3.222 0 0 1 8 6.303a3.24 3.24 0 0 1-.544.743c-.65.664-1.563.991-2.71.991-.652 0-1.236-.081-1.727-.291l-.023.116v4.255c.419.323 2.722 1.433 5.002 1.433ZM6.762 2.83c-.193-.206-.637-.413-1.682-.297-1.019.113-1.479.404-1.713.7-.247.312-.369.789-.369 1.554 0 .793.129 1.171.308 1.371.162.181.519.379 1.442.379.853 0 1.339-.235 1.638-.54.315-.322.527-.827.617-1.553.117-.935-.037-1.395-.241-1.614Zm4.155-.297c-1.044-.116-1.488.091-1.681.297-.204.219-.359.679-.242 1.614.091.726.303 1.231.618 1.553.299.305.784.54 1.638.54.922 0 1.28-.198 1.442-.379.179-.2.308-.578.308-1.371 0-.765-.123-1.242-.37-1.554-.233-.296-.693-.587-1.713-.7Z" />
      <path d="M6.25 9.037a.75.75 0 0 1 .75.75v1.501a.75.75 0 0 1-1.5 0V9.787a.75.75 0 0 1 .75-.75Zm4.25.75v1.501a.75.75 0 0 1-1.5 0V9.787a.75.75 0 0 1 1.5 0Z" />
    </svg>
  );
}

function GrokIcon({ size }: { size: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 35 33" fill="none" aria-hidden="true">
      <path
        d="M13.2371 21.0407L24.3186 12.8506C24.8619 12.4491 25.6384 12.6057 25.8973 13.2294C27.2597 16.5185 26.651 20.4712 23.9403 23.1851C21.2297 25.8989 17.4581 26.4941 14.0108 25.1386L10.2449 26.8843C15.6463 30.5806 22.2053 29.6665 26.304 25.5601C29.5551 22.3051 30.562 17.8683 29.6205 13.8673L29.629 13.8758C28.2637 7.99809 29.9647 5.64871 33.449 0.844576C33.5314 0.730667 33.6139 0.616757 33.6964 0.5L29.1113 5.09055V5.07631L13.2343 21.0436"
        fill="currentColor"
      />
      <path
        d="M10.9503 23.0313C7.07343 19.3235 7.74185 13.5853 11.0498 10.2763C13.4959 7.82722 17.5036 6.82767 21.0021 8.2971L24.7595 6.55998C24.0826 6.07017 23.215 5.54334 22.2195 5.17313C17.7198 3.31926 12.3326 4.24192 8.67479 7.90126C5.15635 11.4239 4.0499 16.8403 5.94992 21.4622C7.36924 24.9165 5.04257 27.3598 2.69884 29.826C1.86829 30.7002 1.0349 31.5745 0.36364 32.5L10.9474 23.0341"
        fill="currentColor"
      />
    </svg>
  );
}

function DroidIcon({ size }: { size: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 20 20" aria-hidden="true">
      <rect width="20" height="20" rx="4" fill="#000" />
      <g transform="translate(0.4 0.75)">
        <path
          fill="#fff"
          d="M13.9062 3.20484C13.8706 3.19623 13.8373 3.18019 13.8086 3.15788C13.7799 3.13552 13.7565 3.10743 13.74 3.07546C13.7234 3.04349 13.7142 3.00841 13.7128 2.97263C13.7115 2.93682 13.7181 2.90121 13.7322 2.86815C14.2188 1.71337 14.4334 0.789376 14.087 0.402562C13.1693 -0.623688 9.48933 1.41705 8.31598 2.10822C8.28457 2.12665 8.24942 2.13825 8.21299 2.14222C8.17656 2.14618 8.13967 2.14242 8.10486 2.13122C8.07004 2.12003 8.03809 2.10163 8.01123 2.0773C7.98437 2.05297 7.96323 2.02326 7.94918 1.99024C7.45597 0.83788 6.93748 0.036362 6.41194 0.00160127C5.01894 -0.0913635 3.89616 3.88951 3.56749 5.18697C3.5587 5.22173 3.54233 5.25423 3.5195 5.2822C3.49662 5.31021 3.46781 5.33305 3.43507 5.34918C3.40233 5.3653 3.36639 5.37432 3.32971 5.37561C3.29307 5.37694 3.25656 5.37052 3.22266 5.35677C2.03854 4.88225 1.09066 4.67288 0.694439 5.01078C-0.35788 5.90567 1.73432 9.49452 2.44305 10.6388C2.462 10.6694 2.47393 10.7037 2.47804 10.7392C2.48214 10.7748 2.47833 10.8108 2.46684 10.8447C2.45536 10.8787 2.43646 10.9099 2.41147 10.9361C2.38648 10.9623 2.35598 10.9828 2.32203 10.9965C1.14081 11.4775 0.318936 11.9831 0.282878 12.4956C0.187966 13.8541 4.26959 14.9491 5.60043 15.2696C5.63599 15.2783 5.66919 15.2943 5.69783 15.3167C5.72642 15.339 5.7498 15.3671 5.76625 15.399C5.78275 15.4309 5.79199 15.4659 5.79332 15.5016C5.79469 15.5373 5.78814 15.5729 5.77409 15.6059C5.28751 16.7607 5.07282 17.6851 5.41931 18.0715C6.33693 19.0977 10.0173 17.0574 11.1907 16.3662C11.2221 16.3477 11.2573 16.3361 11.2937 16.3321C11.3302 16.3281 11.3671 16.3318 11.4019 16.343C11.4368 16.3542 11.4687 16.3727 11.4955 16.397C11.5224 16.4214 11.5435 16.4511 11.5575 16.4842C12.0507 17.6362 12.5688 18.4377 13.0947 18.4729C14.4877 18.5654 15.6105 14.5849 15.9388 13.2871C15.9476 13.2524 15.9641 13.2199 15.987 13.192C16.0099 13.164 16.0388 13.1412 16.0716 13.1251C16.1043 13.1091 16.1403 13.1001 16.177 13.0988C16.2136 13.0975 16.2502 13.1039 16.284 13.1177C17.4681 13.5922 18.4156 13.8012 18.8122 13.4637C19.8646 12.5688 17.7719 8.97953 17.0632 7.83525C17.0444 7.80462 17.0326 7.77034 17.0286 7.73485C17.0245 7.69932 17.0284 7.66335 17.0399 7.62944C17.0514 7.59549 17.0702 7.56436 17.0951 7.53817C17.12 7.51198 17.1504 7.49129 17.1842 7.47758C18.3659 6.99659 19.1877 6.4909 19.2234 5.97838C19.3187 4.61989 15.2367 3.52497 13.9062 3.20484ZM12.3081 1.90249C12.5758 2.37055 11.1961 5.48935 10.1699 7.67079C10.1527 7.70725 10.1245 7.73772 10.0891 7.75809C10.0536 7.77847 10.0126 7.78776 9.97155 7.78473C9.93052 7.7817 9.8914 7.76646 9.85952 7.74112C9.82761 7.71573 9.80444 7.68146 9.79313 7.64286C9.37866 6.22454 8.90493 4.55809 8.39805 3.14341C8.37815 3.08787 8.37915 3.02724 8.40087 2.97239C8.42258 2.9175 8.46361 2.87195 8.51658 2.84386C9.78235 2.16966 11.9483 1.27437 12.3081 1.90249ZM6.24201 2.28849C6.77045 2.43481 8.05612 5.59161 8.91198 7.84176C8.92628 7.87935 8.92839 7.9203 8.91811 7.95914C8.90779 7.99794 8.88558 8.03274 8.85441 8.0589C8.8232 8.08505 8.78457 8.10126 8.74367 8.10534C8.70276 8.10946 8.66156 8.10126 8.62559 8.08185C7.30304 7.36603 5.76082 6.51318 4.37652 5.86242C4.32231 5.83676 4.27921 5.79322 4.25483 5.73947C4.23046 5.68575 4.22644 5.62532 4.24348 5.56898C4.65089 4.22058 5.53204 2.09246 6.24201 2.28849ZM2.23251 6.74474C2.71204 6.48363 5.91044 7.82923 8.14688 8.83002C8.18431 8.84675 8.21556 8.87424 8.23645 8.90884C8.25734 8.94339 8.26687 8.98341 8.26376 9.02343C8.26061 9.06344 8.24503 9.10156 8.219 9.13268C8.19301 9.16376 8.15787 9.1864 8.11828 9.19743C6.66435 9.60162 4.95511 10.0636 3.50449 10.558C3.44763 10.5772 3.38554 10.5762 3.32938 10.555C3.27322 10.5339 3.22655 10.4939 3.19779 10.4423C2.50771 9.2079 1.58802 7.09558 2.23251 6.74474ZM2.62832 12.6606C2.77794 12.1452 6.0153 10.8914 8.32261 10.0567C8.36116 10.0428 8.40319 10.0407 8.44297 10.0508C8.4828 10.0608 8.51849 10.0825 8.5453 10.1129C8.57208 10.1433 8.58874 10.181 8.59293 10.2209C8.59711 10.2607 8.5887 10.3009 8.56881 10.336C7.83438 11.6258 6.95986 13.1298 6.29258 14.4794C6.26651 14.5325 6.22187 14.5747 6.16671 14.5986C6.11158 14.6224 6.04954 14.6263 5.99168 14.6096C4.60903 14.2147 2.42689 13.353 2.62832 12.6606ZM7.19776 16.5707C6.92961 16.1031 8.30977 12.9839 9.33597 10.8029C9.35313 10.7664 9.38136 10.7359 9.41679 10.7155C9.45227 10.6952 9.49326 10.6859 9.53429 10.6889C9.57537 10.6919 9.61445 10.7072 9.64632 10.7325C9.67824 10.7579 9.7014 10.7922 9.71272 10.8308C10.1272 12.2487 10.6009 13.9156 11.1078 15.3303C11.1276 15.3858 11.1265 15.4463 11.1047 15.5011C11.0829 15.5559 11.0418 15.6014 10.9888 15.6294C9.7235 16.3023 7.5571 17.1993 7.19901 16.5707H7.19776ZM13.2638 16.1847C12.735 16.0388 11.4493 12.8817 10.5935 10.6315C10.5791 10.5938 10.5769 10.5528 10.5872 10.5139C10.5975 10.475 10.6198 10.4401 10.6511 10.414C10.6823 10.3878 10.7211 10.3716 10.762 10.3676C10.803 10.3635 10.8443 10.3719 10.8803 10.3914C12.2024 11.1072 13.745 11.9605 15.1289 12.6113C15.1832 12.6368 15.2264 12.6803 15.2508 12.7341C15.2752 12.7878 15.2792 12.8483 15.262 12.9047C14.855 14.2551 13.9738 16.3811 13.2638 16.1847ZM17.2733 11.7285C16.7934 11.99 13.5954 10.644 11.3586 9.64322C11.3211 9.62648 11.2899 9.599 11.269 9.5644C11.2481 9.52984 11.2386 9.48983 11.2417 9.44981C11.2448 9.40979 11.2604 9.37168 11.2864 9.34056C11.3124 9.30947 11.3476 9.28688 11.3871 9.27584C12.8415 8.87165 14.5503 8.40962 16.0009 7.91529C16.0579 7.89601 16.1201 7.89706 16.1763 7.91832C16.2326 7.93958 16.2793 7.97963 16.3081 8.03133C16.9977 9.26534 17.9174 11.378 17.2733 11.7285ZM16.8775 5.81266C16.7275 6.32842 13.4905 7.58227 11.1832 8.41693C11.1446 8.43092 11.1025 8.43302 11.0627 8.42299C11.0228 8.41293 10.987 8.39122 10.9602 8.36075C10.9334 8.33027 10.9168 8.29248 10.9126 8.2525C10.9085 8.21257 10.917 8.17231 10.937 8.13719C11.6711 6.84781 12.5456 5.3434 13.2129 3.99379C13.2391 3.94088 13.2837 3.8988 13.3389 3.87504C13.394 3.85127 13.456 3.84735 13.5138 3.86404C14.8964 4.26096 17.0785 5.12028 16.8775 5.81266Z"
        />
      </g>
    </svg>
  );
}

function KiloIcon({ size }: { size: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 512 512" fill="none" aria-hidden="true" className="rounded-[2px]">
      <path d="M512 0H0V512H512V0Z" fill="black" />
      <path
        d="M322 377H377V421H307.857L278 391.143V322H322V377ZM421 307.857L391.143 278H322V322L377 322V377H421V307.857ZM234 278H190V322H234V278ZM91 391.143L120.857 421H234V377H135V278H91V391.143ZM371.172 189.999V120.856L341.315 90.9995H278V135H327.172V189.999H278V233.999H421V189.999H371.172ZM135 91H91V233.999H135V184.5H190V233.999H234V184.5L190 140.5H135V91ZM234 91H190V140.5H234V91Z"
        fill="#FAF74F"
      />
    </svg>
  );
}

function PiIcon({ size }: { size: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 800 800" fill="currentColor" aria-hidden="true">
      <path
        fillRule="evenodd"
        d="M165.29 165.29 H517.36 V400 H400 V517.36 H282.65 V634.72 H165.29 Z M282.65 282.65 V400 H400 V282.65 Z"
      />
      <path d="M517.36 400 H634.72 V634.72 H517.36 Z" />
    </svg>
  );
}

function OmpIcon({ size }: { size: number }) {
  const gradientId = `${useId().replace(/:/g, "")}-omp-gradient`;
  return (
    <svg width={size} height={size} viewBox="0 0 64 64" aria-hidden="true">
      <defs>
        <linearGradient id={gradientId} x1="0" y1="0" x2="1" y2="1">
          <stop offset="0" stopColor="oklch(0.7 0.24 340)" />
          <stop offset="0.5" stopColor="oklch(0.62 0.21 295)" />
          <stop offset="1" stopColor="oklch(0.81 0.14 200)" />
        </linearGradient>
      </defs>
      <path fill={`url(#${gradientId})`} d="M10 14h44v9H43v33h-9V23h-9v22h-9V23H10z" />
    </svg>
  );
}

function AiderIcon({ size }: { size: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 436 436" aria-hidden="true">
      <g transform="translate(0,436) scale(0.1,-0.1)" fill="currentColor" stroke="none">
        <path d="M0 2180 l0 -2180 2180 0 2180 0 0 2180 0 2180 -2180 0 -2180 0 0 -2180z m2705 1818 c20 -20 28 -121 30 -398 l2 -305 216 -5 c118 -3 218 -8 222 -12 3 -3 10 -46 15 -95 5 -48 16 -126 25 -172 17 -86 17 -81 -17 -233 -14 -67 -13 -365 2 -438 21 -100 22 -159 5 -247 -24 -122 -24 -363 1 -458 23 -88 23 -213 1 -330 -9 -49 -17 -109 -17 -132 l0 -43 203 0 c111 0 208 -4 216 -9 10 -6 18 -51 27 -148 8 -76 16 -152 20 -168 7 -39 -23 -361 -37 -387 -10 -18 -21 -19 -214 -16 -135 2 -208 7 -215 14 -22 22 -33 301 -21 501 6 102 8 189 5 194 -8 13 -417 12 -431 -2 -12 -12 -8 -146 8 -261 8 -55 8 -95 1 -140 -6 -35 -14 -99 -17 -143 -9 -123 -14 -141 -41 -154 -18 -8 -217 -11 -679 -11 l-653 0 -11 33 c-31 97 -43 336 -27 533 5 56 6 113 2 128 l-6 26 -194 0 c-211 0 -252 4 -261 28 -12 33 -17 392 -6 522 15 186 -2 174 260 180 115 3 213 8 217 12 4 4 1 52 -5 105 -7 54 -17 130 -22 168 -7 56 -5 91 11 171 10 55 22 130 26 166 4 36 10 72 15 79 7 12 128 15 665 19 l658 5 8 30 c5 18 4 72 -3 130 -12 115 -7 346 11 454 10 61 10 75 -1 82 -8 5 -300 9 -650 9 l-636 0 -27 25 c-18 16 -26 34 -26 57 0 18 -5 87 -10 153 -10 128 5 449 22 472 5 7 26 13 46 15 78 6 1281 3 1287 -4z" />
        <path d="M1360 1833 c0 -5 -1 -164 -3 -356 l-2 -347 625 -1 c704 -1 708 -1 722 7 5 4 7 20 4 38 -29 141 -32 491 -6 595 9 38 8 45 -7 57 -15 11 -139 13 -675 14 -362 0 -658 -3 -658 -7z" />
      </g>
    </svg>
  );
}

function JunieIcon({ size }: { size: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 40 40" fill="none" aria-hidden="true">
      <path d="M25 15H35V16.75C35 29 30.5001 35 16.5001 35H15V25H16.5001C22.6251 25 25 22.875 25 16.75V15Z" fill="currentColor" />
      <rect x="5" y="15" width="10" height="10" fill="currentColor" />
      <rect x="15" y="5" width="10" height="10" fill="currentColor" />
    </svg>
  );
}

function ZaiIcon({ size }: { size: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="currentColor" fillRule="evenodd" aria-hidden="true">
      <path d="M8.07 1.333L6.618 3.302H.435L1.887 1.333h6.184zM15.503 12.699L14.052 14.667h-6.161l1.449-1.968h6.163zM16 1.333L6.176 14.667H0L9.824 1.333H16z" />
    </svg>
  );
}

function FreehandIcon({ size }: { size: number }) {
  const prefix = `${useId().replace(/:/g, "")}-fh`;
  return (
    <svg width={size} height={size} viewBox="0 0 512 512" aria-hidden="true">
      <defs>
        <radialGradient id={`${prefix}-b0`} gradientUnits="userSpaceOnUse" cx="-88" cy="392" r="285">
          <stop offset="0" stopColor="#FFC42E" stopOpacity="1" />
          <stop offset="1" stopColor="#FFC42E" stopOpacity="0" />
        </radialGradient>
        <radialGradient id={`${prefix}-b1`} gradientUnits="userSpaceOnUse" cx="256" cy="195" r="273">
          <stop offset="0" stopColor="#FF8A2A" stopOpacity="1" />
          <stop offset="1" stopColor="#FF8A2A" stopOpacity="0" />
        </radialGradient>
        <radialGradient id={`${prefix}-b2`} gradientUnits="userSpaceOnUse" cx="626" cy="307" r="273">
          <stop offset="0" stopColor="#22C3F3" stopOpacity="1" />
          <stop offset="1" stopColor="#22C3F3" stopOpacity="0" />
        </radialGradient>
        <radialGradient id={`${prefix}-b3`} gradientUnits="userSpaceOnUse" cx="209" cy="405" r="273">
          <stop offset="0" stopColor="#3A78FF" stopOpacity="1" />
          <stop offset="1" stopColor="#3A78FF" stopOpacity="0" />
        </radialGradient>
        <radialGradient id={`${prefix}-b4`} gradientUnits="userSpaceOnUse" cx="411" cy="-80" r="285">
          <stop offset="0" stopColor="#FF8A2A" stopOpacity="1" />
          <stop offset="1" stopColor="#FF8A2A" stopOpacity="0" />
        </radialGradient>
        <radialGradient id={`${prefix}-b5`} gradientUnits="userSpaceOnUse" cx="299" cy="-176" r="322">
          <stop offset="0" stopColor="#FF4A4A" stopOpacity="1" />
          <stop offset="1" stopColor="#FF4A4A" stopOpacity="0" />
        </radialGradient>
        <radialGradient id={`${prefix}-b6`} gradientUnits="userSpaceOnUse" cx="194" cy="20" r="285">
          <stop offset="0" stopColor="#FF4D8D" stopOpacity="1" />
          <stop offset="1" stopColor="#FF4D8D" stopOpacity="0" />
        </radialGradient>
        <radialGradient id={`${prefix}-b7`} gradientUnits="userSpaceOnUse" cx="129" cy="600" r="298">
          <stop offset="0" stopColor="#7A4DFF" stopOpacity="1" />
          <stop offset="1" stopColor="#7A4DFF" stopOpacity="0" />
        </radialGradient>
        <radialGradient id={`${prefix}-b8`} gradientUnits="userSpaceOnUse" cx="-1" cy="680" r="322">
          <stop offset="0" stopColor="#3A78FF" stopOpacity="1" />
          <stop offset="1" stopColor="#3A78FF" stopOpacity="0" />
        </radialGradient>
      </defs>
      <rect width="512" height="512" rx="115.2" fill="#D43DD0" />
      <rect width="512" height="512" rx="115.2" fill={`url(#${prefix}-b0)`} />
      <rect width="512" height="512" rx="115.2" fill={`url(#${prefix}-b1)`} />
      <rect width="512" height="512" rx="115.2" fill={`url(#${prefix}-b2)`} />
      <rect width="512" height="512" rx="115.2" fill={`url(#${prefix}-b3)`} />
      <rect width="512" height="512" rx="115.2" fill={`url(#${prefix}-b4)`} />
      <rect width="512" height="512" rx="115.2" fill={`url(#${prefix}-b5)`} />
      <rect width="512" height="512" rx="115.2" fill={`url(#${prefix}-b6)`} />
      <rect width="512" height="512" rx="115.2" fill={`url(#${prefix}-b7)`} />
      <rect width="512" height="512" rx="115.2" fill={`url(#${prefix}-b8)`} />
      <path
        fill="#FFFFFF"
        d="M144.48 320.96 Q138.94 322.57 133.89 319.79 Q128.85 317.01 127.24 311.48 Q125.63 305.94 128.41 300.89 Q131.19 295.84 136.72 294.25 Q159.71 287.53 185.64 270.45 Q193.69 265.15 201.54 259.19 Q202.69 239.12 203.73 215.12 Q203.87 211.9 203.94 210.29 Q204.02 208.67 204.15 205.64 Q205.41 177 206.27 162.67 Q206.36 161.16 206.53 158.1 Q207.97 132.97 211.33 121.05 Q217.83 97.98 233.78 85.52 Q248.19 74.3 266.21 74.92 Q284.55 75.54 297.68 88.19 Q307.99 98.12 312.94 114.07 Q323.08 146.85 302.17 186.96 Q285.01 219.9 253.16 251.2 Q252.34 267.19 251.62 278.19 Q251.18 284.9 250.69 291.29 Q261.23 287.11 272.76 283.31 Q316.55 268.9 369.51 261.57 Q375.21 260.79 379.8 264.26 Q384.39 267.74 385.18 273.45 Q385.96 279.15 382.49 283.74 Q379.01 288.34 373.31 289.13 Q331.28 294.93 295.25 305.5 Q269.05 313.18 247.8 322.83 Q245.44 344.39 242.41 360.93 Q237.72 386.4 232.21 399.96 Q225.47 416.56 213.48 426.29 Q199.06 438.02 181.68 437.02 Q169.08 436.29 160.13 428.85 Q146.49 417.55 147.18 396.58 Q147.71 380.35 156.11 363.72 Q165.44 345.27 184.68 329.02 Q190.46 324.14 196.98 319.54 Q198.11 308.69 199.17 295.02 Q171.29 313.13 144.48 320.96 Z M255.2 207.55 Q259.84 201.82 264 196.04 Q282.02 170.92 287.03 149.53 Q289.15 140.49 288.54 133.02 Q287.83 124.41 284.23 116.74 Q282.29 112.57 279.74 109.78 Q273.78 103.23 269.15 107.19 Q263.56 111.97 260.02 128.95 Q258.63 135.62 257.91 149.5 Q257.85 150.7 257.81 151.29 L257.28 161.8 L256.66 174.53 Q256.17 184.94 255.28 205.78 Q255.24 206.7 255.2 207.55 Z M191.14 361.36 Q182.08 371.78 178.06 383.03 Q175.58 389.98 175.08 395.73 Q174.75 399.54 175.44 402.8 Q176.02 405.52 176.84 406.12 Q177.11 405.94 177.5 405.54 Q179.18 403.84 181.07 399.86 Q183.65 394.4 185.78 386.6 Q188.27 377.54 191.14 361.36 Z"
      />
    </svg>
  );
}

const PRESET_ALIASES: Record<string, string> = {
  claude: "claude-code",
  "claude-acp": "claude-code",
  "claude-agent-acp": "claude-code",
  "claude-agent-teams": "claude-code",
  "codex-acp": "codex",
  "codex-cli": "codex",
  "gemini-cli": "gemini",
  "opencode-cli": "opencode",
  "opencode-v2": "opencode2",
  "github-copilot-cli": "copilot",
  "grok-build": "grok",
  "factory-droid": "droid",
  agy: "antigravity",
  "antigravity-acp": "antigravity",
  dsb: "dsh",
  "amp-acp": "amp",
  auggie: "aug",
  "codebuddy-code": "codebuddy",
  "kimi-code": "kimi",
  "muse-code": "muse",
  "pi-acp": "pi",
  kilocode: "kilo",
  "freehand-ai": "freehand",
  "freehand-acp": "freehand",
};

const SVG_ICONS: Record<string, (size: number) => ReactNode> = {
  "claude-code": (size) => <ClaudeIcon size={size} />,
  codex: (size) => <OpenAIIcon size={size} />,
  opencode: (size) => <OpenCodeIcon size={size} />,
  opencode2: (size) => <OpenCodeIcon size={size} />,
  copilot: (size) => <CopilotIcon size={size} />,
  grok: (size) => <GrokIcon size={size} />,
  droid: (size) => <DroidIcon size={size} />,
  kilo: (size) => <KiloIcon size={size} />,
  pi: (size) => <PiIcon size={size} />,
  omp: (size) => <OmpIcon size={size} />,
  aider: (size) => <AiderIcon size={size} />,
  junie: (size) => <JunieIcon size={size} />,
  "glm-acp-agent": (size) => <ZaiIcon size={size} />,
  freehand: (size) => <FreehandIcon size={size} />,
};

const PNG_ICONS: Record<string, string> = {
  amp: ampUrl,
  ante: anteUrl,
  antigravity: antigravityUrl,
  aug: augUrl,
  autohand: autohandUrl,
  cline: clineUrl,
  codebuddy: codebuddyUrl,
  codebuff: codebuffUrl,
  "command-code": commandCodeUrl,
  continue: continueUrl,
  crush: crushUrl,
  cursor: cursorUrl,
  devin: devinUrl,
  dsh: dshUrl,
  freebuff: freebuffUrl,
  gemini: geminiUrl,
  goose: gooseUrl,
  hermes: hermesUrl,
  jcode: jcodeUrl,
  kimi: kimiUrl,
  kiro: kiroUrl,
  "mimo-code": mimoCodeUrl,
  "minimax-code": minimaxCodeUrl,
  "mistral-vibe": mistralVibeUrl,
  muse: museUrl,
  openclaude: openclaudeUrl,
  openclaw: openclawUrl,
  "prime-agent": primeAgentUrl,
  qoder: qoderUrl,
  "qoder-cn": qoderCnUrl,
  "qwen-code": qwenCodeUrl,
  reasonix: reasonixUrl,
  rovo: rovoUrl,
  trae: traeUrl,
  zcode: zcodeUrl,
};

const FALLBACK_PALETTES = [
  "bg-violet-500/15 border-violet-500/25 text-violet-600 dark:text-violet-400",
  "bg-cyan-500/15 border-cyan-500/25 text-cyan-600 dark:text-cyan-400",
  "bg-amber-500/15 border-amber-500/25 text-amber-600 dark:text-amber-400",
  "bg-emerald-500/15 border-emerald-500/25 text-emerald-600 dark:text-emerald-400",
  "bg-rose-500/15 border-rose-500/25 text-rose-600 dark:text-rose-400",
  "bg-blue-500/15 border-blue-500/25 text-blue-600 dark:text-blue-400",
];

function hashString(input: string): number {
  let h = 0;
  for (let i = 0; i < input.length; i += 1) {
    h = (h * 31 + input.charCodeAt(i)) >>> 0;
  }
  return h;
}

function normalizePreset(preset?: string | null): string | null {
  if (!preset) return null;
  const key = preset.trim().toLowerCase();
  return PRESET_ALIASES[key] ?? key;
}

function inferKnownPreset(hint?: string | null): string | null {
  if (!hint) return null;
  const base = hint.trim().split(/[\\/]/).pop()?.replace(/\.exe$/i, "") ?? "";
  const candidates = [
    base.toLowerCase(),
    base.toLowerCase().replace(/[\s_]+/g, "-"),
  ];
  for (const candidate of candidates) {
    if (!candidate) continue;
    const normalized = PRESET_ALIASES[candidate] ?? candidate;
    if (normalized in SVG_ICONS || normalized in PNG_ICONS) return normalized;
  }
  return null;
}

/**
 * Resolve the brand icon props for an ACP session by matching its harness
 * config first, then falling back to known preset/command/name hints so the
 * icon renders even before `harnesses` finishes loading or for custom configs.
 */
export function resolveHarnessIconProps(
  session: {
    harness_id: string;
    harness_name: string;
    agent_info?: { name?: string | null } | null;
  },
  harnesses: ReadonlyArray<{
    id: string;
    name: string;
    preset?: string | null;
    command?: string | null;
  }>,
): { preset: string | null; name: string; custom: boolean } {
  const matched = harnesses.find((item) => item.id === session.harness_id);
  const preset =
    matched?.preset ??
    inferKnownPreset(session.harness_id) ??
    inferKnownPreset(matched?.command) ??
    inferKnownPreset(session.agent_info?.name) ??
    inferKnownPreset(session.harness_name);
  return {
    preset: preset ?? null,
    name: matched?.name || session.harness_name,
    custom: !preset,
  };
}

function renderBrandGlyph(key: string | null, size: number): ReactNode | null {
  if (!key) return null;
  const svg = SVG_ICONS[key];
  if (svg) return svg(size);
  const png = PNG_ICONS[key];
  if (png) {
    return (
      <img
        src={png}
        width={size}
        height={size}
        alt=""
        aria-hidden="true"
        draggable={false}
        className="block shrink-0 rounded-[3px] object-contain"
        style={{ width: size, height: size }}
      />
    );
  }
  return null;
}

export function AcpAgentIcon({
  preset,
  name,
  dimmed = false,
  custom = false,
  variant = "badge",
  size,
}: {
  preset?: string | null;
  name: string;
  dimmed?: boolean;
  custom?: boolean;
  variant?: "badge" | "inline";
  size?: number;
}) {
  const key = normalizePreset(preset);
  const glyphSize = size ?? (variant === "inline" ? 14 : 18);
  const glyph = renderBrandGlyph(key, glyphSize);
  const letter = (name.trim()[0] || "A").toUpperCase();

  if (variant === "inline") {
    if (glyph) {
      return (
        <span
          aria-hidden="true"
          className={cn(
            "inline-flex shrink-0 items-center justify-center text-foreground transition-opacity",
            dimmed && "opacity-55 saturate-50",
          )}
          style={{ width: glyphSize, height: glyphSize }}
        >
          {glyph}
        </span>
      );
    }
    if (custom) {
      return (
        <Terminal
          aria-hidden="true"
          className={cn("shrink-0 text-muted-foreground", dimmed && "opacity-60")}
          style={{ width: glyphSize, height: glyphSize }}
        />
      );
    }
    return (
      <span
        aria-hidden="true"
        className={cn(
          "inline-flex shrink-0 items-center justify-center rounded-[3px] bg-current/15 text-[9px] font-bold leading-none",
          dimmed && "opacity-55",
        )}
        style={{ width: glyphSize, height: glyphSize }}
      >
        {letter}
      </span>
    );
  }

  if (glyph) {
    return (
      <span
        aria-hidden="true"
        className={cn(
          "flex size-8 shrink-0 items-center justify-center rounded-lg border border-border/60 bg-muted/45 text-foreground transition-opacity dark:bg-white/[0.04]",
          dimmed && "opacity-55 saturate-50",
        )}
      >
        {glyph}
      </span>
    );
  }

  if (custom) {
    return (
      <span
        aria-hidden="true"
        className={cn(
          "flex size-8 shrink-0 items-center justify-center rounded-lg border border-border/60 bg-muted/45 text-muted-foreground dark:bg-white/[0.04]",
          dimmed && "opacity-60",
        )}
      >
        <Terminal className="size-4" />
      </span>
    );
  }

  const palette = FALLBACK_PALETTES[hashString(key || name) % FALLBACK_PALETTES.length];
  return (
    <span
      aria-hidden="true"
      className={cn(
        "flex size-8 shrink-0 items-center justify-center rounded-lg border text-xs font-bold tracking-tight transition-opacity",
        palette,
        dimmed && "opacity-55 saturate-50",
      )}
    >
      {letter}
    </span>
  );
}
