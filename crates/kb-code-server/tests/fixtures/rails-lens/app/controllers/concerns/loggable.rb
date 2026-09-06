# Writes the hour next to what a visitor did.
module Loggable
  def note_hour = logger.info(Time.now.hour)
end
