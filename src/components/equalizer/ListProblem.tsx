import { useTranslation } from "react-i18next";
import { ListMessage, MessageButton } from "./PickRow";

interface ListProblemProps {
  message: string;
  /** Without it, trying again wouldn't help. */
  onRetry?: () => void;
}

/** The headphone list can't be had. */
export default function ListProblem({ message, onRetry }: ListProblemProps) {
  const { t } = useTranslation("player");
  return (
    <ListMessage title={message}>
      {onRetry && (
        <>
          <p>{t("equalizer.choose.offline")}</p>
          <div className="mt-2">
            <MessageButton onClick={onRetry}>
              {t("equalizer.choose.tryAgain")}
            </MessageButton>
          </div>
        </>
      )}
    </ListMessage>
  );
}
