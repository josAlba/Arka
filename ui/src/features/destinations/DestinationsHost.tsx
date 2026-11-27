/** The detail and the wizard of the destinations, mounted once (the schematic opens them too). */
import { DestinationDetail } from './components/DestinationDetail';
import { DestinationWizard } from './components/DestinationWizard';

export function DestinationsHost() {
  return (
    <>
      <DestinationDetail />
      <DestinationWizard />
    </>
  );
}
