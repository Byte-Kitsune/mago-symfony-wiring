<?php

declare(strict_types=1);

namespace Symfony\Contracts\Service\Attribute {
    #[\Attribute(\Attribute::TARGET_METHOD | \Attribute::TARGET_PROPERTY)]
    final class Required {}
}

namespace App {
    use Symfony\Contracts\Service\Attribute\Required;

    final class Clock {}

    // The container calls the #[Required] setter, so $clock counts as initialized.
    final class RequiredSetter
    {
        private Clock $clock;

        #[Required]
        public function setClock(Clock $clock): void
        {
            $this->clock = $clock;
        }

        public function clock(): Clock
        {
            return $this->clock;
        }
    }

    trait ClockAware
    {
        private Clock $traitClock;

        #[Required]
        public function setTraitClock(Clock $clock): void
        {
            $this->traitClock = $clock;
        }
    }

    final class RequiredTraitSetter
    {
        use ClockAware;

        public function clock(): Clock
        {
            return $this->traitClock;
        }
    }

    // Control: nobody guarantees this call, so the property must stay reported.
    final class PlainSetter
    {
        private Clock $clock;

        public function setClock(Clock $clock): void
        {
            $this->clock = $clock;
        }

        public function clock(): Clock
        {
            return $this->clock;
        }
    }
}
