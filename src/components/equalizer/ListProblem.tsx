import { useTranslation } from "react-i18next";
import { ListMessage, MessageButton } from "./PickRow";

interface ListProblemProps {
  message: string;
  /** What to do about it. Without one, trying again wouldn't help. */
  hint: string | null;
  onRetry: () => void;
  isRetrying?: boolean;
}

/** The headphone list can't be had. */
export default function ListProblem({
  message,
  hint,
  onRetry,
  isRetrying,
}: ListProblemProps) {
  const { t } = useTranslation("player");
  return (
    <ListMessage title={message}>
      {hint && (
        <>
          <p>{hint}</p>
          <div className="mt-2">
            <MessageButton onClick={onRetry} isBusy={isRetrying}>
              {t("equalizer.choose.tryAgain")}
            </MessageButton>
          </div>
        </>
      )}
    </ListMessage>
  );
}
