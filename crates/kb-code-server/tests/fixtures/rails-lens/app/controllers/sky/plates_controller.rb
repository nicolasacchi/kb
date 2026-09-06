# Glass plates, one page for each.
module Sky
  class PlatesController < ApplicationController
    def dynamic
      render partial: whatever_fits
    end

    def row_preview
      # Two files answer to this name.
      render partial: 'row'
    end

    def notes_tab
      render partial: 'notes_tab_content', layout: false
    end

    def show
      @plate = Plate.find_by!(number: params[:id])
    end

    private

    def whatever_fits = %w[row notes_tab_content].sample
  end
end
