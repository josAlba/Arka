/** The detail and the wizard of the destinations, mounted once (the schematic opens them too). */
import { DestinationDetail } from './components/DestinationDetail';
import { DestinationWizard } from './components/DestinationWizard';
import { TransferWizard } from './components/TransferWizard';
import { UnlockDialog } from './components/UnlockDialog';
import { RecoveryWizard } from './components/RecoveryWizard';

export function DestinationsHost() {
  return (
    <>
      <DestinationDetail />
      <DestinationWizard />
      <TransferWizard />
      <UnlockDialog />
      <RecoveryWizard />
    </>
  );
}
