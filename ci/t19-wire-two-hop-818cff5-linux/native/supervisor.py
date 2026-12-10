"""Original deadline exception used by preserved native adapters."""
class DeadlineElapsed(RuntimeError):
    def __init__(self,stage,elapsed_seconds):
        self.stage=stage
        self.elapsed_seconds=elapsed_seconds
        super().__init__("Original deadline elapsed during "+stage)
